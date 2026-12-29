//! Phase 3 exit tests (spec §120, §132): Octopus tells symptoms from
//! causes, repairs the cause, and stops retrying what does not work.

use std::{path::Path, time::Duration};

use octopus_contracts::{
    AcceptanceCriterion, Attribution, BudgetLimits, Confidence, GoalContract, TaskState, Usage,
};
use octopus_core::{Backend, Journal, Kernel, ReviewMode, RunConfig, RunResult, run_task};
use octopus_providers::{
    Block, ModelRequest, ModelResponse, ProviderToolCall, Role, StopReason, mock::FnProvider,
};
use octopus_tools::{ToolLimits, Toolbox, Workspace};
use serde_json::json;
use tokio_util::sync::CancellationToken;

/// The Python interpreter, if one is installed.
fn python() -> Option<&'static str> {
    ["python3", "python"].into_iter().find(|p| {
        std::process::Command::new(p)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    })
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

/// The newest message's text when it is a user text (the task or a repair
/// message), `None` when it is tool results.
fn last_text(req: &ModelRequest) -> Option<String> {
    let m = req.messages.last()?;
    if m.role != Role::User {
        return None;
    }
    let text: String = m
        .content
        .iter()
        .filter_map(|b| match b {
            Block::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    (!text.is_empty()).then_some(text)
}

/// A kernel over a fresh directory; `fixture` writes the project and
/// returns the acceptance criteria.
async fn setup(
    calls: u32,
    fixture: impl FnOnce(&Path) -> Vec<AcceptanceCriterion>,
) -> (tempfile::TempDir, Kernel, Toolbox) {
    let dir = tempfile::tempdir().expect("tmp");
    let criteria = fixture(dir.path());
    let toolbox = Toolbox::new(
        Workspace::new(dir.path()).expect("ws"),
        ToolLimits::default(),
    );
    let goal = GoalContract::from_objective("fix the labels", criteria);
    std::fs::create_dir_all(dir.path().join(".octopus")).expect("state dir");
    let journal = Journal::open(&dir.path().join(".octopus/octopus.db"))
        .await
        .expect("journal");
    let limits = BudgetLimits {
        max_model_calls: Some(calls),
        ..BudgetLimits::default()
    };
    let kernel = Kernel::start(journal, goal, "mock/fn", limits, None)
        .await
        .expect("kernel");
    (dir, kernel, toolbox)
}

async fn run<F: Fn(&ModelRequest) -> ModelResponse + Send + Sync>(
    kernel: &mut Kernel,
    toolbox: &Toolbox,
    provider: &FnProvider<F>,
    max_repairs: u32,
) -> RunResult {
    let cfg = RunConfig {
        max_repairs: Some(max_repairs),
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

const HELPER: &str = "def label(value, unit):\n    \"\"\"label(5, 'USD') -> '5 USD'.\"\"\"\n    return value + \" \" + unit\n";
const FIXED: &str = "def label(value, unit):\n    \"\"\"label(5, 'USD') -> '5 USD'.\"\"\"\n    return f\"{value} {unit}\"\n";

/// A project whose shared helper `app/util.py::label` breaks three callers,
/// each with its own check.
fn shared_bug(root: &Path, py: &str) -> Vec<AcceptanceCriterion> {
    write(root, "app/__init__.py", "");
    write(root, "app/util.py", HELPER);
    let callers = [
        ("report", "render", "USD"),
        ("invoice", "line", "pcs"),
        ("stock", "level", "units"),
    ];
    let mut criteria = Vec::new();
    for (module, func, unit) in callers {
        write(
            root,
            &format!("app/{module}.py"),
            &format!(
                "from app.util import label\n\n\ndef {func}(n):\n    return label(n, \"{unit}\")\n"
            ),
        );
        write(
            root,
            &format!("tests/check_{module}.py"),
            &format!(
                "import os, sys\nsys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))\nfrom app.{module} import {func}\nassert {func}(5) == \"5 {unit}\", {func}(5)\n"
            ),
        );
        criteria.push(AcceptanceCriterion::deterministic(
            format!("{func} shows the unit"),
            format!("{py} tests/check_{module}.py"),
        ));
    }
    criteria
}

/// §132 Root-cause diagnosis: a bug in a shared component. The system
/// reproduces the problem, names the shared helper (not its callers) as the
/// cause, and verifies a targeted repair.
#[tokio::test]
async fn s132_a_bug_in_a_shared_component_is_traced_to_it_and_repaired_there() {
    let Some(py) = python() else {
        // CI must run it; a developer machine without Python may skip it.
        assert!(
            std::env::var_os("CI").is_none(),
            "the §132 exit test needs Python on CI"
        );
        eprintln!("skipped: no Python interpreter");
        return;
    };
    let (dir, mut kernel, toolbox) = setup(12, |root| shared_bug(root, py)).await;

    // The agent first patches the symptom in one caller. Only a diagnosis
    // naming the helper sends it to the cause.
    let provider = FnProvider::new(|req: &ModelRequest| match last_text(req) {
        None => finish(),
        Some(t) if t.contains("`label` in app/util.py") => call(
            "w",
            "write_file",
            json!({ "path": "app/util.py", "content": FIXED }),
        ),
        Some(_) => call(
            "e",
            "edit_file",
            json!({
                "path": "app/report.py",
                "old_text": "label(n, \"USD\")",
                "new_text": "label(str(n), \"USD\")"
            }),
        ),
    });
    let r = run(&mut kernel, &toolbox, &provider, 3).await;
    assert_eq!(r.state, TaskState::Verified, "{:?} {:?}", r.gate, r.blocker);
    assert_eq!(r.attempts, 2);

    // One diagnosis: the two checks still failing after the caller patch
    // both fail inside the helper, and failed again when reproduced.
    let records = kernel.failures();
    assert_eq!(records.len(), 1, "{records:#?}");
    let rec = &records[0];
    assert_eq!(rec.reproduced, Some(true));
    assert_eq!(rec.criterion_ids.len(), 2);
    assert!(rec.symptom.starts_with("TypeError"), "{}", rec.symptom);
    let lead = &rec.hypotheses[0];
    let at = lead.location.as_ref().expect("located");
    assert_eq!(
        (at.path.as_str(), at.function.as_deref(), at.line),
        ("app/util.py", Some("label"), Some(3)),
        "the cause, not a caller: {lead:#?}"
    );
    assert_eq!(lead.attribution, Attribution::ImplementationDefect);
    assert_eq!(lead.confidence, Confidence::StronglySupported);
    assert!(
        lead.support
            .iter()
            .any(|s| s.contains("app/invoice.py") && s.contains("not where it starts")),
        "callers are reported as where the symptom shows: {:?}",
        lead.support
    );

    // Experience: the fix at the suspected origin made the checks pass,
    // so the hypothesis is confirmed, and the lesson says where it was.
    let resolved = kernel.resolutions();
    assert_eq!(resolved.len(), 1, "{resolved:#?}");
    let res = &resolved[0];
    assert_eq!(res.failure_id, rec.id);
    assert!(res.verified && res.touched_origin, "{res:#?}");
    assert_eq!(res.correction_paths, ["app/util.py"]);
    assert_eq!(res.confidence, Confidence::Confirmed);
    assert!(
        res.lesson.contains("the cause was in app/util.py"),
        "{}",
        res.lesson
    );

    // The record and its outcome are kept in the journal for later runs.
    let journal = Journal::open(&dir.path().join(".octopus/octopus.db"))
        .await
        .expect("journal");
    let kept = journal.failures(None, 10).await.expect("failures");
    assert_eq!(kept.len(), 1);
    assert_eq!(&kept[0].0, rec);
    assert_eq!(kept[0].1.as_ref(), Some(res));
    if let Ok(keep) = std::env::var("OCTOPUS_KEEP_FIXTURE") {
        let _ = std::fs::remove_dir_all(&keep);
        let _ = std::fs::create_dir_all(&keep);
        // The journal is in WAL mode: its recent pages are in the side files.
        for f in ["octopus.db", "octopus.db-wal", "octopus.db-shm"] {
            let _ = std::fs::copy(
                dir.path().join(".octopus").join(f),
                Path::new(&keep).join(f),
            );
        }
    }

    // The agent was told where the cause is, and how sure Octopus is.
    let texts: Vec<String> = provider.requests().iter().filter_map(last_text).collect();
    let repair = &texts[1];
    assert!(
        repair.contains("Likely cause (strongly supported)"),
        "{repair}"
    );
    assert!(repair.contains("Do not patch each caller"), "{repair}");
}

/// §26: the same failure after repairs makes Octopus change approach,
/// then stop and say why, instead of retrying until the budget runs out.
#[tokio::test]
async fn s26_a_failure_that_keeps_coming_back_stops_the_run() {
    let check = if cfg!(windows) {
        "findstr /C:\"ok\" result.txt"
    } else {
        "grep -q ok result.txt"
    };
    let (_dir, mut kernel, toolbox) = setup(20, |_| {
        vec![AcceptanceCriterion::deterministic("result is ok", check)]
    })
    .await;
    // An agent that never changes anything.
    let provider = FnProvider::new(|_: &ModelRequest| finish());
    let r = run(&mut kernel, &toolbox, &provider, 5).await;

    assert_eq!(r.attempts, 3, "stopped on the third identical failure");
    assert_eq!(r.state, TaskState::Failed);
    // Every diagnosis ends with an outcome, here "still failing".
    assert_eq!(kernel.failures().len(), 3);
    assert_eq!(kernel.resolutions().len(), 3);
    assert!(kernel.resolutions().iter().all(|r| !r.verified));
    let blocker = r.blocker.expect("disclosed");
    assert!(blocker.contains("same failure came back"), "{blocker}");
    let texts: Vec<String> = provider.requests().iter().filter_map(last_text).collect();
    assert!(
        !texts[1].contains("Your last change did not change"),
        "the first repair is targeted"
    );
    assert!(
        texts[2].contains("Your last change did not change"),
        "the second asks for a new approach"
    );
}

/// §26: an identical call that keeps returning an identical result gets a
/// note that repeating it tells nothing new.
#[tokio::test]
async fn s26_repeated_calls_without_new_observations_are_flagged() {
    let (_dir, mut kernel, toolbox) = setup(10, |root| {
        write(root, "notes.txt", "nothing new\n");
        Vec::new()
    })
    .await;
    // Reads the same file three times, then finishes.
    let provider = FnProvider::new(|req: &ModelRequest| {
        if req.messages.len() >= 7 {
            finish()
        } else {
            call("r", "read_file", json!({ "path": "notes.txt" }))
        }
    });
    let _ = run(&mut kernel, &toolbox, &provider, 0).await;
    let results: Vec<String> = provider
        .requests()
        .iter()
        .filter_map(|r| r.messages.last())
        .flat_map(|m| &m.content)
        .filter_map(|b| match b {
            Block::ToolResult { content, .. } => Some(content.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 3, "{results:?}");
    assert!(
        !results[1].contains("[Octopus:"),
        "twice is not yet a pattern"
    );
    assert!(
        results[2].contains("made this exact call 3 times"),
        "{}",
        results[2]
    );
}
