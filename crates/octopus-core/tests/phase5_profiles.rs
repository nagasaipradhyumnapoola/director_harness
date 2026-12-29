//! Phase 5: profiles as data, bounded escalation, minimum context and the
//! strict tool set, end to end with a scripted model.

use octopus_contracts::{
    AcceptanceCriterion, BudgetLimits, EventKind, GoalContract, MemoryCategory, TaskState, Usage,
};
use octopus_core::{
    Backend, Journal, Kernel, ModelTier, Profile, RunConfig,
    context::TaskContext,
    memory::{MemoryStore, NewMemory},
    run_task, run_task_with,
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

fn finish(id: &str) -> ModelResponse {
    call(id, "finish", json!({"summary": "done"}))
}

fn check_contains(word: &str, file: &str) -> String {
    if cfg!(windows) {
        format!("findstr /C:\"{word}\" {file}")
    } else {
        format!("grep -q {word} {file}")
    }
}

async fn setup() -> (tempfile::TempDir, Kernel, Toolbox) {
    let dir = tempfile::tempdir().expect("tmp");
    let toolbox = Toolbox::new(
        Workspace::new(dir.path()).expect("ws"),
        ToolLimits::default(),
    );
    let goal = GoalContract::from_objective(
        "make out.txt say fixed",
        vec![AcceptanceCriterion::deterministic(
            "out.txt says fixed",
            check_contains("fixed", "out.txt"),
        )],
    );
    let journal = Journal::in_memory().await.expect("journal");
    let limits = BudgetLimits {
        max_model_calls: Some(20),
        ..BudgetLimits::default()
    };
    let kernel = Kernel::start(journal, goal, "mock/scripted", limits, None)
        .await
        .expect("kernel");
    (dir, kernel, toolbox)
}

async fn events(kernel: &Kernel) -> Vec<EventKind> {
    kernel
        .journal()
        .events_after(kernel.run_id(), 0)
        .await
        .expect("events")
        .into_iter()
        .map(|e| e.kind)
        .collect()
}

#[tokio::test]
async fn a_selected_profile_climbs_on_evidence_at_most_twice() {
    let (_dir, mut kernel, toolbox) = setup().await;
    // Two false claims of done, then the work.
    let model = ScriptedProvider::new([
        finish("f1"),
        finish("f2"),
        call(
            "w",
            "write_file",
            json!({"path": "out.txt", "content": "fixed\n"}),
        ),
        finish("f3"),
    ]);
    let cfg = RunConfig {
        profile: Profile::Direct,
        escalate: true,
        profile_reasons: vec!["a short task".into()],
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
    assert_eq!(r.state, TaskState::Verified);
    // Direct alone allows one repair round; the climb made room for the third.
    assert_eq!(r.attempts, 3);
    let ev = events(&kernel).await;
    let selected: Vec<_> = ev
        .iter()
        .filter_map(|k| match k {
            EventKind::ProfileSelected {
                profile, reasons, ..
            } => Some((profile.as_str(), reasons.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(selected, [("direct", vec!["a short task".to_owned()])]);
    let climbs: Vec<_> = ev
        .iter()
        .filter_map(|k| match k {
            EventKind::ProfileEscalated {
                from, to, evidence, ..
            } => Some((from.as_str(), to.as_str(), evidence.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(climbs.len(), 2, "{climbs:?}");
    assert_eq!((climbs[0].0, climbs[0].1), ("direct", "standard"));
    assert_eq!((climbs[1].0, climbs[1].1), ("standard", "diagnostic"));
    assert!(climbs[0].2.contains("failing"), "{}", climbs[0].2);
    // Diagnosis came on with the climb.
    assert!(
        ev.iter()
            .any(|k| matches!(k, EventKind::FailureDiagnosed { .. }))
    );
    // The journal gives the stats what they need, under the start profile.
    let runs = kernel.journal().profile_runs().await.expect("runs");
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(
        (
            run.profile.as_str(),
            run.final_profile.as_str(),
            run.escalations,
            run.state.as_str()
        ),
        ("direct", "diagnostic", 2, "VERIFIED")
    );
    assert_eq!(run.usage.model_calls, 4);
    let st = octopus_core::profile::stats(&runs);
    assert_eq!((st[0].runs, st[0].verified, st[0].escalated), (1, 1, 1));
}

#[tokio::test]
async fn a_profile_the_user_named_is_kept() {
    let (_dir, mut kernel, toolbox) = setup().await;
    let model = ScriptedProvider::new((0..5).map(|i| finish(&format!("f{i}"))));
    let cfg = RunConfig {
        profile: Profile::Direct,
        escalate: false,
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
    assert_eq!(r.attempts, 2, "direct: one repair round");
    let ev = events(&kernel).await;
    assert!(
        !ev.iter()
            .any(|k| matches!(k, EventKind::ProfileEscalated { .. }))
    );
    // No baseline in direct: the only checks are the two verifications.
    let checks = ev
        .iter()
        .filter(|k| matches!(k, EventKind::EvidenceRecorded { .. }))
        .count();
    assert_eq!(checks, 2);
}

#[tokio::test]
async fn direct_keeps_the_pinned_rules_and_nothing_else() {
    let (_dir, mut kernel, toolbox) = setup().await;
    let memory = MemoryStore::in_memory().await.expect("memory");
    let mut rule = NewMemory::from_user(MemoryCategory::Security, "Never print the API key.");
    rule.pinned = true;
    memory.add(rule).await.expect("add");
    memory
        .add(NewMemory::from_user(
            MemoryCategory::Architecture,
            "out.txt is generated by make out from the fixed template.",
        ))
        .await
        .expect("add");
    let ctx = TaskContext {
        memory: Some(memory),
        ..TaskContext::default()
    };
    let model = ScriptedProvider::new([
        call(
            "w",
            "write_file",
            json!({"path": "out.txt", "content": "fixed\n"}),
        ),
        finish("f"),
    ]);
    let cfg = RunConfig {
        profile: Profile::Direct,
        ..RunConfig::default()
    };
    let r = run_task_with(
        &mut kernel,
        &toolbox,
        Backend::Native(&model),
        None,
        &cfg,
        &CancellationToken::new(),
        &ctx,
    )
    .await
    .expect("run");
    assert_eq!(r.state, TaskState::Verified);
    let first = &model.requests()[0];
    let text = serde_json::to_string(&first.messages).expect("json");
    assert!(text.contains("Never print the API key."), "{text}");
    assert!(
        !text.contains("fixed template"),
        "searched memory leaked: {text}"
    );
    let tools: Vec<&str> = first.tools.iter().map(|t| t.name.as_str()).collect();
    assert!(!tools.contains(&"recall"), "{tools:?}");
}

#[tokio::test]
async fn a_light_model_cannot_overwrite_a_file_but_can_edit_it() {
    let (dir, mut kernel, toolbox) = setup().await;
    std::fs::write(dir.path().join("out.txt"), "keep this\nbroken\n").expect("write");
    let model = ScriptedProvider::new([
        call(
            "o",
            "write_file",
            json!({"path": "out.txt", "content": "fixed\n"}),
        ),
        call(
            "e",
            "edit_file",
            json!({"path": "out.txt", "old_text": "broken", "new_text": "fixed"}),
        ),
        finish("f"),
    ]);
    let cfg = RunConfig {
        profile: Profile::Standard,
        model_tier: ModelTier::Light,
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
    assert_eq!(r.state, TaskState::Verified);
    let text = std::fs::read_to_string(dir.path().join("out.txt")).expect("read");
    assert!(
        text.contains("keep this"),
        "the rewrite went through: {text}"
    );
    let write = model.requests()[0]
        .tools
        .iter()
        .find(|t| t.name == "write_file")
        .expect("write_file offered")
        .description
        .clone();
    assert!(write.contains("new file"), "{write}");
    let tier = events(&kernel).await.into_iter().find_map(|k| match k {
        EventKind::ProfileSelected { model_tier, .. } => Some(model_tier),
        _ => None,
    });
    assert_eq!(tier.as_deref(), Some("light"));
}
