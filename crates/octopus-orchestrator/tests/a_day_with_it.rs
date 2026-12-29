//! The Orchestrator as somebody uses it: it asks and is answered, its model
//! fails, work ends while it thinks, a worker is redirected, there is
//! nothing to check work with, and the project needs its packages.

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use octopus_contracts::Usage;
use octopus_orchestrator::{
    Board, Executor, Job, NativeExecutor, NewItem, Outcome, Report, Settings, Status, Supervisor,
};
use octopus_providers::{
    Block, ModelProvider, ModelRequest, ModelResponse, ProviderError, ProviderToolCall, StopReason,
    async_trait, mock::FnProvider,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

fn answer(text: &str, calls: &[(&str, Value)]) -> ModelResponse {
    static N: AtomicUsize = AtomicUsize::new(0);
    ModelResponse {
        text: text.into(),
        tool_calls: calls
            .iter()
            .map(|(name, args)| ProviderToolCall {
                id: format!("c{}", N.fetch_add(1, Ordering::SeqCst)),
                name: (*name).into(),
                args: args.clone(),
                meta: None,
            })
            .collect(),
        stop: StopReason::EndTurn,
        usage: Usage::default(),
        content: Vec::new(),
        note: None,
    }
}

type Think = dyn Fn(usize, &str) -> Result<ModelResponse, ProviderError> + Send + Sync;

/// Thinks with a function of how often it was asked and all it was told.
struct Brain {
    asked: AtomicUsize,
    slow: Duration,
    think: Box<Think>,
}

fn brain(
    slow: u64,
    think: impl Fn(usize, &str) -> Result<ModelResponse, ProviderError> + Send + Sync + 'static,
) -> Arc<Brain> {
    Arc::new(Brain {
        asked: AtomicUsize::new(0),
        slow: Duration::from_millis(slow),
        think: Box::new(think),
    })
}

#[async_trait]
impl ModelProvider for Brain {
    fn model_ref(&self) -> &str {
        "test/brain"
    }

    async fn complete(&self, req: &ModelRequest) -> Result<ModelResponse, ProviderError> {
        let n = self.asked.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(self.slow).await;
        let told: String = req
            .messages
            .iter()
            .flat_map(|m| &m.content)
            .map(|b| match b {
                Block::Text { text } => format!("{text}\n"),
                Block::ToolResult { content, .. } => format!("{content}\n"),
                Block::ToolUse { .. } | Block::Thinking { .. } => String::new(),
            })
            .collect();
        (self.think)(n, &told)
    }
}

/// Writes a file named as its item, after `ms` milliseconds.
#[derive(Default)]
struct Hands {
    ms: u64,
    /// One that got no direction works until it is stopped.
    waits_for_direction: bool,
    started: Mutex<Vec<String>>,
}

#[async_trait]
impl Executor for Hands {
    async fn run(&self, job: Job, cancel: CancellationToken) -> Outcome {
        if let Ok(mut s) = self.started.lock() {
            s.push(job.item.guidance.clone().unwrap_or_default());
        }
        tokio::select! {
            () = tokio::time::sleep(if self.waits_for_direction && job.item.guidance.is_none() {
                Duration::from_secs(50)
            } else {
                Duration::from_millis(self.ms)
            }) => {}
            () = cancel.cancelled() => {
                return Outcome { failure: Some("stopped".into()), ..Outcome::default() };
            }
        }
        let name = job.item.title.replace(' ', "-");
        std::fs::write(job.workspace.join(format!("{name}.txt")), "done\n").expect("write");
        let unchecked = job.item.checks.is_empty();
        Outcome {
            verified: !unchecked,
            unchecked,
            ..Outcome::default()
        }
    }
}

struct Place {
    repo: PathBuf,
    state: PathBuf,
    board: Board,
    _tmp: tempfile::TempDir,
}

async fn place(checks: &[&str]) -> Place {
    let tmp = tempfile::tempdir().expect("tmp");
    let (repo, state) = (tmp.path().join("repo"), tmp.path().join("state"));
    std::fs::create_dir_all(&repo).expect("repo");
    std::fs::write(repo.join("list.txt"), "first\n").expect("write");
    let board = Board::open(&state).await.expect("board");
    let s = Settings {
        enabled: true,
        allowed_checks: checks.iter().map(|c| (*c).to_owned()).collect(),
        worker_model: Some("test/hand".into()),
        ..Settings::default()
    };
    board.save_settings(&s).await.expect("settings");
    Place {
        repo: repo.canonicalize().expect("repo"),
        state,
        board,
        _tmp: tmp,
    }
}

impl Place {
    async fn run(
        &self,
        goal: Option<&str>,
        brain: Option<Arc<Brain>>,
        hands: Arc<dyn Executor>,
    ) -> Report {
        let sup = Supervisor {
            repo: self.repo.clone(),
            state_dir: self.state.clone(),
            board: self.board.clone(),
            executor: hands,
            brain: brain.map(|b| b as Arc<dyn ModelProvider>),
            tick: Duration::from_millis(30),
            verified: None,
            secrets: Default::default(),
        };
        let never = CancellationToken::new();
        tokio::time::timeout(Duration::from_secs(60), sup.run(goal, &never))
            .await
            .expect("it ends")
            .expect("it runs")
    }

    async fn item(&self, id: &str) -> octopus_orchestrator::Item {
        self.board.item(id).await.expect("board").expect("item")
    }

    async fn kinds(&self) -> Vec<String> {
        let e = self.board.events_since(0, 500).await.expect("events");
        e.into_iter().map(|e| e.kind).collect()
    }
}

const PASS: &str = "exit 0";

fn plan(titles: &[&str], checks: &[&str]) -> (&'static str, Value) {
    let items: Vec<Value> = titles
        .iter()
        .map(|t| json!({"title": t, "objective": "Do it.", "checks": checks, "touches": [format!("{t}.txt")]}))
        .collect();
    ("plan_work", json!({ "items": items }))
}

/// It asked, and stopped as there was nothing else to do. What the user
/// then says is the answer, not another goal: it knows the goal and what
/// was said before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_after_it_stopped_goes_on_with_the_same_conversation() {
    let p = place(&[PASS]).await;
    let asks = brain(0, |_, _| {
        Ok(answer("Which colour should the shop be?", &[]))
    });
    let r = p
        .run(
            Some("Paint the shop"),
            Some(asks),
            Arc::new(Hands::default()),
        )
        .await;
    assert_eq!(r.said.as_deref(), Some("Which colour should the shop be?"));
    let said = p.board.messages(10).await.expect("messages");
    assert!(
        said.iter()
            .any(|m| m.to == "user" && m.kind == "said" && m.body.contains("Which colour")),
        "the user reads it: {said:?}"
    );

    p.board
        .send("user", "orchestrator", "direction", "Green", None)
        .await
        .expect("say");
    let told = Arc::new(Mutex::new(String::new()));
    let keep = told.clone();
    let goes_on = brain(0, move |n, all| {
        if n == 0 {
            *keep.lock().expect("lock") = all.to_owned();
            return Ok(answer("", &[plan(&["paint"], &[PASS])]));
        }
        if all.contains("task_completed") {
            return Ok(answer(
                "",
                &[("finish", json!({"summary": "It is green."}))],
            ));
        }
        Ok(answer("The painter is at work.", &[]))
    });
    let r = p.run(None, Some(goes_on), Arc::new(Hands::default())).await;
    assert_eq!(r.finished.as_deref(), Some("It is green."));
    let told = told.lock().expect("lock").clone();
    for t in ["Paint the shop", "Which colour", "Green"] {
        assert!(told.contains(t), "{t} is known: {told}");
    }
    assert_eq!(
        p.board.goal().await.expect("goal").as_deref(),
        Some("Paint the shop")
    );
    assert!(p.repo.join("paint.txt").is_file());
}

/// A model that cannot be reached for a moment costs nothing: what it was
/// asked for is asked again, whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_model_that_fails_is_asked_again_with_everything() {
    let p = place(&[PASS]).await;
    let b = brain(0, |n, all| match n {
        0 | 2 => Err(ProviderError::Http("connection reset".into())),
        1 => {
            assert!(all.contains("Goal: Tidy"), "{all}");
            Ok(answer("", &[plan(&["one"], &[PASS])]))
        }
        // It had planned before it was cut off, and hears why it is back.
        3 => {
            assert!(all.contains("cut short"), "{all}");
            Ok(answer("Planned.", &[]))
        }
        _ => Ok(answer("", &[("finish", json!({"summary": "Tidy."}))])),
    });
    let r = p
        .run(Some("Tidy"), Some(b), Arc::new(Hands::default()))
        .await;
    assert_eq!(r.finished.as_deref(), Some("Tidy."));
    assert_eq!(p.board.items().await.expect("items").len(), 1, "once");
    let kinds = p.kinds().await;
    assert_eq!(kinds.iter().filter(|k| *k == "model_failed").count(), 2);
}

/// A wrong key does not get better by waiting. The work under way is
/// brought in all the same, and the reason is told.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_that_is_refused_ends_it_once_the_work_has_landed() {
    let p = place(&[PASS]).await;
    let b = brain(0, |n, _| match n {
        0 => Ok(answer("", &[plan(&["one", "two"], &[PASS])])),
        _ => Err(ProviderError::Status {
            status: 401,
            body: "no such key".into(),
        }),
    });
    let hands = Arc::new(Hands {
        ms: 300,
        ..Hands::default()
    });
    let r = p.run(Some("Two things"), Some(b.clone()), hands).await;
    assert!(r.stopped.as_deref().is_some_and(|s| s.contains("401")));
    assert_eq!(b.asked.load(Ordering::SeqCst), 2, "not asked again");
    assert!(p.repo.join("one.txt").is_file() && p.repo.join("two.txt").is_file());
}

/// An agent that plans may think for minutes. Workers that end meanwhile
/// are brought in, and the next ones start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_lands_while_it_thinks() {
    let p = place(&[PASS]).await;
    p.board
        .add_items(
            &[
                NewItem {
                    key: Some("a".into()),
                    title: "first".into(),
                    objective: "Do it.".into(),
                    checks: vec![PASS.into()],
                    ..NewItem::default()
                },
                NewItem {
                    title: "second".into(),
                    objective: "Do it.".into(),
                    checks: vec![PASS.into()],
                    depends_on: vec!["a".into()],
                    ..NewItem::default()
                },
            ],
            "user",
            None,
            0,
            20,
        )
        .await
        .expect("items");
    let repo = p.repo.clone();
    let b = brain(4_000, move |n, _| {
        if n == 0 {
            // It has only now finished its first thought.
            assert!(repo.join("second.txt").is_file(), "both landed meanwhile");
        }
        Ok(answer("", &[("finish", json!({"summary": "Done."}))]))
    });
    let r = p
        .run(Some("Both"), Some(b), Arc::new(Hands::default()))
        .await;
    assert_eq!(r.finished.as_deref(), Some("Done."));
}

/// The worker that takes over with the new direction is left to work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_redirect_replaces_one_worker_and_not_its_successor() {
    let p = place(&[PASS]).await;
    let b = brain(0, |n, all| match n {
        0 => Ok(answer("", &[plan(&["page"], &[PASS])])),
        1 => Ok(answer("Started.", &[])),
        2 => Ok(answer(
            "",
            &[(
                "retry_work",
                json!({"item": "t1", "guidance": "Use the new font."}),
            )],
        )),
        _ if all.contains("all work has ended") => {
            Ok(answer("", &[("finish", json!({"summary": "Done."}))]))
        }
        _ => Ok(answer("It starts over.", &[])),
    });
    let hands = Arc::new(Hands {
        ms: 1_200,
        waits_for_direction: true,
        ..Hands::default()
    });
    let board = p.board.clone();
    let (thinks, works) = (b.clone(), hands.clone());
    let says = tokio::spawn(async move {
        // Once it has said that the work began, and it did.
        while thinks.asked.load(Ordering::SeqCst) < 2
            || works.started.lock().expect("lock").is_empty()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        board
            .send("user", "orchestrator", "direction", "Another font", None)
            .await
    });
    let r = p.run(Some("A page"), Some(b), hands.clone()).await;
    says.await.expect("task").expect("said");
    assert_eq!(r.finished.as_deref(), Some("Done."));
    let started = hands.started.lock().expect("lock").clone();
    assert_eq!(started, ["", "Use the new font."], "two workers, no more");
    assert!(p.repo.join("page.txt").is_file());
}

/// Where the user has allowed no command there is nothing to check work
/// with. It is done all the same, and waits for the user's look.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_checks_the_user_looks_before_it_is_brought_in() {
    let p = place(&[]).await;
    let b = brain(0, |n, _| match n {
        0 => Ok(answer("", &[plan(&["poem"], &[])])),
        1 => Ok(answer("The poem is being written.", &[])),
        _ => Ok(answer("", &[("finish", json!({"summary": "A poem."}))])),
    });
    let (board, repo) = (p.board.clone(), p.repo.clone());
    let user = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let Some(i) = board.item("t1").await.expect("board") else {
                continue;
            };
            if i.status == Status::AwaitingApproval {
                assert!(!repo.join("poem.txt").exists(), "not before");
                let from = [Status::AwaitingApproval];
                let to = Status::Approved;
                assert!(board.transition("t1", &from, to, None).await.expect("ok"));
                return i.note.unwrap_or_default();
            }
        }
    });
    let r = p
        .run(Some("A poem"), Some(b), Arc::new(Hands::default()))
        .await;
    assert!(user.await.expect("user").contains("look at the change"));
    assert_eq!(r.finished.as_deref(), Some("A poem."));
    assert!(p.repo.join("poem.txt").is_file());
}

/// The usual check of a project, its tests, passes before the work too. That
/// it still does is no failure, and no proof: the user looks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checks_that_passed_before_leave_it_to_the_user() {
    let check = if cfg!(windows) {
        "findstr first list.txt"
    } else {
        "grep -q first list.txt"
    };
    let p = place(&[check]).await;
    p.board
        .add_items(
            &[NewItem {
                title: "note".into(),
                objective: "Write it.".into(),
                checks: vec![check.into()],
                ..NewItem::default()
            }],
            "user",
            None,
            0,
            20,
        )
        .await
        .expect("items");
    let writes = Arc::new(FnProvider::new(|r: &ModelRequest| {
        if r.messages.len() == 1 {
            let note = json!({"path": "note.txt", "content": "hello\n"});
            answer("", &[("write_file", note)])
        } else {
            answer("", &[("finish", json!({"summary": "written"}))])
        }
    }));
    let hands = Arc::new(NativeExecutor {
        provider: writes,
        secrets: Default::default(),
    });
    let (board, repo) = (p.board.clone(), p.repo.clone());
    let user = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let Some(i) = board.item("t1").await.expect("board") else {
                continue;
            };
            assert_ne!(i.status, Status::Failed, "{:?}", i.note);
            if i.status == Status::AwaitingApproval {
                assert!(!repo.join("note.txt").exists(), "not before");
                let from = [Status::AwaitingApproval];
                let to = Status::Approved;
                assert!(board.transition("t1", &from, to, None).await.expect("ok"));
                return i.note.unwrap_or_default();
            }
        }
    });
    p.run(None, None, hands).await;
    assert!(user.await.expect("user").contains("look at the change"));
    assert_eq!(p.item("t1").await.status, Status::Integrated);
    assert!(p.repo.join("note.txt").is_file());
}

/// The checks of most projects need what `npm install` left there, which
/// git ignores. Workers and the merged result have it, and it is no part
/// of what they did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checks_find_the_packages_and_the_project_gets_only_the_work() {
    let check = if cfg!(windows) {
        "findstr ok node_modules\\pkg\\index.js"
    } else {
        "grep -q ok node_modules/pkg/index.js"
    };
    let does = if cfg!(windows) {
        "findstr hello note.txt"
    } else {
        "grep -q hello note.txt"
    };
    let p = place(&[check, does]).await;
    std::fs::create_dir_all(p.repo.join("node_modules/pkg")).expect("dir");
    std::fs::write(p.repo.join("node_modules/pkg/index.js"), "ok\n").expect("write");
    std::fs::write(p.repo.join("package.json"), "{}\n").expect("write");
    std::fs::write(p.repo.join(".gitignore"), "node_modules/\n").expect("write");
    let probe = p.state.join("probe");
    std::fs::create_dir_all(&probe).expect("dir");
    if let Err(e) = octopus_orchestrator::integrate::outfit(&p.repo, &probe).await {
        // What started this test does not let it follow links.
        assert!(e.contains("Start Octopus by itself"), "{e}");
        return;
    }
    p.board
        .add_items(
            &[NewItem {
                title: "note".into(),
                objective: "Write it.".into(),
                checks: vec![check.into(), does.into()],
                ..NewItem::default()
            }],
            "user",
            None,
            0,
            20,
        )
        .await
        .expect("items");
    let writes = Arc::new(FnProvider::new(|r: &ModelRequest| {
        if r.messages.len() == 1 {
            answer(
                "",
                &[(
                    "write_file",
                    json!({"path": "note.txt", "content": "hello\n"}),
                )],
            )
        } else {
            answer("", &[("finish", json!({"summary": "written"}))])
        }
    }));
    let hands = Arc::new(NativeExecutor {
        provider: writes,
        secrets: Default::default(),
    });
    p.run(None, None, hands).await;
    let i = p.item("t1").await;
    assert_eq!(i.status, Status::Integrated, "{:?}", i.note);
    let events = p.board.events_since(0, 100).await.expect("events");
    let done = events
        .iter()
        .find(|e| e.kind == "task_completed")
        .expect("it landed");
    assert_eq!(done.detail["files_changed"], json!(["note.txt"]));
    let kept = std::fs::read_to_string(p.repo.join("node_modules/pkg/index.js"));
    assert_eq!(kept.expect("kept"), "ok\n");
}
