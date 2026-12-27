//! Workers at the same time never leave a conflict to solve (ADR-054):
//! items that name the same file take turns, work that meets other work is
//! done again on top of it, and only wishes that cannot both hold are put
//! to someone.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use director_orchestrator::worker::{Executor, Job, Outcome};
use director_orchestrator::{Board, NewItem, Settings, Status, Supervisor};
use tokio_util::sync::CancellationToken;

fn contains(word: &str, file: &str) -> String {
    if cfg!(windows) {
        format!("findstr /C:\"{word}\" {file}")
    } else {
        format!("grep -q '{word}' {file}")
    }
}

/// Fails when both files are there.
fn not_both(a: &str, b: &str) -> String {
    if cfg!(windows) {
        format!("if exist {a} if exist {b} exit 1")
    } else {
        format!("! ( test -e {a} && test -e {b} )")
    }
}

/// A worker that does as its item's title says, on the files as it finds
/// them, and takes a moment for it.
#[derive(Default)]
struct Hands {
    now: AtomicUsize,
    most: AtomicUsize,
    guidance: Mutex<Vec<String>>,
    who: Mutex<Vec<(String, String)>>,
}

#[director_providers::async_trait]
impl Executor for Hands {
    async fn run(&self, job: Job, _: CancellationToken) -> Outcome {
        let n = self.now.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(n, Ordering::SeqCst);
        if let Some(g) = &job.item.guidance {
            self.guidance.lock().expect("lock").push(g.clone());
        }
        let who = job.who.clone().unwrap_or_default();
        let done = (job.item.title.clone(), who);
        self.who.lock().expect("lock").push(done);
        let words: Vec<&str> = job.item.title.split(' ').collect();
        let at = |f: &str| job.workspace.join(f);
        let read = |f: &str| std::fs::read_to_string(at(f)).unwrap_or_default();
        let was = read(words[1]);
        tokio::time::sleep(Duration::from_millis(400)).await;
        match words[0] {
            // Adds a line at the end, where everyone else does.
            "add" => std::fs::write(at(words[1]), format!("{was}{}\n", words[2])),
            "set" => std::fs::write(at(words[1]), format!("{}\n", words[2])),
            // Makes its file, or, seeing the other's, adds to that one.
            "make" if at(words[2]).exists() => {
                std::fs::write(at(words[2]), format!("{}{}\n", read(words[2]), words[1]))
            }
            "make" => std::fs::write(at(words[1]), format!("{}\n", words[1])),
            other => panic!("{other}"),
        }
        .expect("write");
        self.now.fetch_sub(1, Ordering::SeqCst);
        Outcome {
            verified: true,
            state: "VERIFIED".into(),
            summary: "done".into(),
            ..Outcome::default()
        }
    }
}

struct Ran {
    board: Board,
    hands: Arc<Hands>,
    repo: std::path::PathBuf,
    _tmp: tempfile::TempDir,
}

async fn run(items: Vec<NewItem>, integration: Vec<String>) -> Ran {
    run_with(items, "user", integration, Vec::new(), &[]).await
}

/// What `by` planned, where the user also allows `others` to work.
async fn run_checked(items: Vec<NewItem>, by: &str, allowed: Vec<String>, others: &[&str]) -> Ran {
    run_with(items, by, Vec::new(), allowed, others).await
}

async fn run_with(
    items: Vec<NewItem>,
    by: &str,
    integration: Vec<String>,
    allowed: Vec<String>,
    others: &[&str],
) -> Ran {
    let tmp = tempfile::tempdir().expect("tmp");
    let (repo, state) = (tmp.path().join("repo"), tmp.path().join("state"));
    std::fs::create_dir_all(&repo).expect("repo");
    std::fs::write(repo.join("list.txt"), "first\n").expect("write");
    let repo = repo.canonicalize().expect("repo");
    let board = Board::open(&state).await.expect("board");
    let s = Settings {
        enabled: true,
        max_workers: 8,
        // Meeting other work is no failure of the worker's.
        max_attempts: 1,
        check_seconds: 60,
        integration_checks: integration,
        allowed_checks: allowed,
        worker_model: Some("ollama/usual".into()),
        other_workers: others.iter().map(|w| (*w).to_owned()).collect(),
        ..Settings::default()
    };
    board.save_settings(&s).await.expect("settings");
    board
        .add_items(&items, by, None, 0, 20)
        .await
        .expect("items");
    let hands = Arc::new(Hands::default());
    let sup = Supervisor {
        repo: repo.clone(),
        state_dir: state,
        board: board.clone(),
        executor: hands.clone(),
        brain: None,
        tick: Duration::from_millis(30),
        verified: None,
        secrets: Default::default(),
    };
    let none = CancellationToken::new();
    tokio::time::timeout(Duration::from_secs(120), sup.run(None, &none))
        .await
        .expect("it ends")
        .expect("runs");
    Ran {
        board,
        hands,
        repo,
        _tmp: tmp,
    }
}

fn item(title: &str, check: String, touches: &[&str]) -> NewItem {
    NewItem {
        title: title.into(),
        objective: title.into(),
        checks: vec![check],
        touches: touches.iter().map(|t| (*t).to_owned()).collect(),
        ..NewItem::default()
    }
}

impl Ran {
    fn read(&self, f: &str) -> String {
        std::fs::read_to_string(self.repo.join(f))
            .unwrap_or_default()
            .replace("\r\n", "\n")
    }
    async fn events(&self, kind: &str) -> Vec<serde_json::Value> {
        let all = self.board.events_since(0, 1_000).await.expect("events");
        all.into_iter()
            .filter(|e| e.kind == kind)
            .map(|e| e.detail)
            .collect()
    }
    async fn statuses(&self) -> Vec<Status> {
        let all = self.board.items().await.expect("items");
        all.into_iter().map(|i| i.status).collect()
    }
}

fn no_leftovers(repo: &Path) {
    for f in std::fs::read_dir(repo).expect("dir").flatten() {
        let t = std::fs::read_to_string(f.path()).unwrap_or_default();
        assert!(!t.contains("<<<<<<<"), "{}: {t}", f.path().display());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn six_at_once_on_the_same_line_all_land() {
    let words = ["one", "two", "three", "four", "five", "six"];
    let items = words
        .iter()
        .map(|w| item(&format!("add list.txt {w}"), contains(w, "list.txt"), &[]))
        .collect();
    let r = run(items, vec![]).await;
    assert!(r.statuses().await.iter().all(|s| *s == Status::Integrated));
    let list = r.read("list.txt");
    let mut got: Vec<&str> = list.lines().collect();
    assert_eq!(got.remove(0), "first");
    got.sort_unstable();
    let mut want = words;
    want.sort_unstable();
    assert_eq!(got, want, "every line once");
    no_leftovers(&r.repo);
    assert_eq!(r.hands.most.load(Ordering::SeqCst), 6, "all at once");
    assert!(!r.events("redone").await.is_empty());
    assert!(r.events("conflict").await.is_empty());
    let told = r.hands.guidance.lock().expect("lock").join("\n");
    assert!(
        told.contains("What you did in list.txt last time"),
        "{told}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn items_that_name_the_same_file_take_turns_and_others_do_not_wait() {
    let r = run(
        vec![
            item(
                "add list.txt one",
                contains("one", "list.txt"),
                &["list.txt"],
            ),
            item("add list.txt two", contains("two", "list.txt"), &["./"]),
            item("add own.txt x", contains("x", "own.txt"), &["own.txt"]),
        ],
        vec![],
    )
    .await;
    assert!(r.statuses().await.iter().all(|s| *s == Status::Integrated));
    assert_eq!(r.read("list.txt"), "first\none\ntwo\n");
    assert!(r.events("redone").await.is_empty(), "nothing met");
    let held = r.events("held").await;
    assert!(held.iter().any(|h| h["until"] == "t1"), "{held:?}");
    assert_eq!(r.hands.most.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn work_that_breaks_only_together_is_done_again_with_the_other_in_it() {
    let any = "list.txt a.txt b.txt";
    let r = run(
        vec![
            item("make a.txt b.txt", contains("a.txt", any), &[]),
            item("make b.txt a.txt", contains("b.txt", any), &[]),
        ],
        vec![not_both("a.txt", "b.txt")],
    )
    .await;
    let all = r.board.items().await.expect("items");
    assert!(
        all.iter().all(|i| i.status == Status::Integrated),
        "{all:#?}"
    );
    let (a, b) = (r.read("a.txt"), r.read("b.txt"));
    assert!(a.is_empty() != b.is_empty(), "one file holds both");
    let mut lines: Vec<&str> = a.lines().chain(b.lines()).collect();
    lines.sort_unstable();
    assert_eq!(lines, ["a.txt", "b.txt"]);
    assert_eq!(r.events("redone").await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn wishes_that_cannot_both_hold_keep_the_first_and_ask() {
    let r = run(
        vec![
            item("set list.txt TOP", contains("TOP", "list.txt"), &[]),
            item("set list.txt OTHER", contains("OTHER", "list.txt"), &[]),
        ],
        vec![],
    )
    .await;
    let mut st = r.statuses().await;
    st.sort_by_key(|s| s.to_string());
    assert_eq!(st, [Status::Conflict, Status::Integrated]);
    let list = r.read("list.txt");
    assert!(list == "TOP\n" || list == "OTHER\n", "{list}");
    let c = r.events("conflict").await;
    assert_eq!(c.len(), 1, "{c:?}");
    assert!(c[0]["with"][0].is_string(), "{c:?}");
}

/// Each piece of work goes to whoever it names, and only to those the user
/// allows, unless the user named them (ADR-099).
#[tokio::test(flavor = "multi_thread")]
async fn work_goes_to_whom_it_names_among_those_the_user_allows() {
    let give = |who: &[Option<&str>]| -> Vec<NewItem> {
        let one = |(n, w): (usize, &Option<&str>)| NewItem {
            who: w.map(Into::into),
            ..item(
                &format!("set f{n}.txt DONE"),
                contains("DONE", &format!("f{n}.txt")),
                &[],
            )
        };
        who.iter().enumerate().map(one).collect()
    };
    let named = [None, Some("agent/codex:gpt-5@high"), Some("agent/claude")];
    for (by, last) in [("user", "agent/claude"), ("orchestrator", "ollama/usual")] {
        let items = give(&named);
        let checks = items.iter().flat_map(|i| i.checks.clone()).collect();
        let ran = run_checked(items, by, checks, &["agent/codex:gpt-5@high"]).await;
        let mut who = ran.hands.who.lock().expect("lock").clone();
        who.sort();
        let who: Vec<&str> = who.iter().map(|(_, w)| w.as_str()).collect();
        assert_eq!(
            who,
            ["ollama/usual", "agent/codex:gpt-5@high", last],
            "{by}"
        );
        let kept = ran.board.workers().await.expect("workers");
        assert!(kept.iter().all(|w| w.who.is_some()), "{kept:?}");
    }
}
