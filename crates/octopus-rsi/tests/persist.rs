//! Persistent mode (ADR-104), on the real cycle with real copies, metrics
//! and archive. Only the model is scripted, and a minute of rest is short.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use octopus_contracts::Usage;
use octopus_orchestrator::worker::{Executor, Job, Outcome};
use octopus_rsi::archive::{Archive, Kind};
use octopus_rsi::config::{self, Config, Direction, Metric, MetricKind};
use octopus_rsi::persist::{self, Goal, Keep, Pace, State};
use octopus_rsi::strategist::{Brief, Hypothesis, Next, Research, So, Strategist};
use tokio_util::sync::CancellationToken;

type Said<T> = Result<(T, Usage), String>;

/// Proposes one step more each time, and decides as it is told.
#[derive(Default)]
struct Scripted {
    decides: Mutex<Vec<Next>>,
    fails: Mutex<Vec<String>>,
    asked: AtomicU32,
    heard: Mutex<Vec<String>>,
}

impl Scripted {
    fn new(decides: &[Next]) -> Self {
        let mut d = decides.to_vec();
        d.reverse();
        Self {
            decides: Mutex::new(d),
            ..Self::default()
        }
    }
}

#[octopus_providers::async_trait]
impl Strategist for Scripted {
    async fn research(&self, _: &Brief) -> Said<Research> {
        Ok((Research::default(), Usage::default()))
    }

    async fn propose(&self, b: &Brief) -> Said<Vec<Hypothesis>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.heard
            .lock()
            .expect("lock")
            .push(b.said.clone().unwrap_or_default());
        if let Some(e) = self.fails.lock().expect("lock").pop() {
            return Err(e);
        }
        // One idea a cycle.
        if b.generation > 1 {
            return Ok((Vec::new(), Usage::default()));
        }
        let at: u32 = b
            .measured
            .lines()
            .find_map(|l| l.strip_prefix("- score: ")?.trim().parse().ok())
            .expect("score");
        let h = Hypothesis {
            title: format!("raise the score from {at}"),
            change: "raise it".into(),
            rationale: String::new(),
            expected_gain: 5.0,
            cost: 1.0,
            kind: Kind::Project,
            skill: None,
            text: None,
            profile: None,
        };
        Ok((vec![h], Usage::default()))
    }

    async fn next(&self, so: &So) -> Said<Next> {
        assert!(so.hours_left > 0.0);
        let next = self.decides.lock().expect("lock").pop();
        let say = String::new();
        Ok((next.unwrap_or(Next::GoOn { say }), Usage::default()))
    }
}

/// Raises the score by 10, and first waits while it is told to.
#[derive(Default)]
struct Worker {
    slow: AtomicBool,
    began: AtomicU32,
}

#[octopus_providers::async_trait]
impl Executor for Worker {
    async fn run(&self, job: Job, cancel: CancellationToken) -> Outcome {
        self.began.fetch_add(1, Ordering::SeqCst);
        while self.slow.load(Ordering::SeqCst) && !cancel.is_cancelled() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let f = job.workspace.join("score.txt");
        let was: u32 = std::fs::read_to_string(&f)
            .expect("read")
            .trim()
            .parse()
            .expect("number");
        std::fs::write(&f, (was + 10).to_string()).expect("write");
        Outcome {
            verified: true,
            state: "verified".into(),
            ..Outcome::default()
        }
    }
}

struct Place {
    _tmp: tempfile::TempDir,
    repo: PathBuf,
    state: PathBuf,
}

fn place(target: Option<f64>) -> Place {
    let tmp = tempfile::tempdir().expect("tmp");
    let (repo, state) = (tmp.path().join("repo"), tmp.path().join("state"));
    std::fs::create_dir_all(&repo).expect("mkdir");
    std::fs::create_dir_all(&state).expect("mkdir");
    std::fs::write(repo.join("score.txt"), "10").expect("write");
    let mut c = Config::new("Raise the score");
    c.enabled = true;
    c.repeats = 1;
    c.metrics = vec![Metric {
        name: "score".into(),
        command: if cfg!(windows) {
            "type score.txt".into()
        } else {
            "cat score.txt".into()
        },
        kind: MetricKind::Number { pattern: None },
        direction: Direction::Higher,
        primary: true,
        mandatory: false,
        min_effect: 1.0,
        tolerance: 0.0,
        target,
        timeout_secs: 60,
    }];
    config::save(&state, &c).expect("save");
    Place {
        _tmp: tmp,
        repo,
        state,
    }
}

fn limited(text: &str) -> Option<Option<u64>> {
    text.contains("limit reached")
        .then_some(Some(4_000_000_000))
}

fn keep<'a>(p: &'a Place, s: &'a Scripted, w: &Arc<Worker>, stop: &CancellationToken) -> Keep<'a> {
    Keep {
        repo: &p.repo,
        state_dir: &p.state,
        strategist: s,
        executor: w.clone(),
        held_out: None,
        policy_protected: Vec::new(),
        deny_commands: Vec::new(),
        limited,
        pace: Pace {
            look: Duration::from_millis(10),
            minute: Duration::from_millis(1),
        },
        stop: stop.clone(),
    }
}

async fn now(p: &Place) -> Goal {
    let a = Archive::open(&p.state).await.expect("open");
    let g = a.goal().await.expect("goal").expect("there");
    a.close().await;
    g
}

async fn set(p: &Place) -> Goal {
    let a = Archive::open(&p.state).await.expect("open");
    let g = a.set_goal("Raise it as far as it goes").await.expect("set");
    a.close().await;
    g
}

async fn until(what: &str, f: impl AsyncFn() -> bool) {
    for _ in 0..1000 {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never: {what}");
}

/// Changes a time of the goal, as if the clock had gone on.
async fn turn_clock(p: &Place, column: &str, minutes_ago: i64) {
    use sqlx::Connection;
    let db = config::dir(&p.state).join("archive.db");
    let mut c = sqlx::SqliteConnection::connect(&format!("sqlite://{}", db.display()))
        .await
        .expect("connect");
    let t = chrono::Utc::now() - chrono::Duration::minutes(minutes_ago);
    let q = format!("UPDATE goals SET {column} = '{}'", t.to_rfc3339());
    sqlx::raw_sql(sqlx::AssertSqlSafe(q))
        .execute(&mut c)
        .await
        .expect("update");
    c.close().await.expect("close");
}

fn say(t: &str) -> String {
    t.to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn it_goes_on_by_itself_until_it_has_its_answer() {
    let p = place(None);
    let g = set(&p).await;
    assert_eq!(g.until - g.started_at, persist::WINDOW);
    let s = Scripted::new(&[
        Next::GoOn {
            say: say("there is more in it"),
        },
        Next::Rest {
            minutes: 20,
            say: say("the build has to end"),
        },
        Next::Finished {
            say: say("40 is as far as it goes"),
        },
    ]);
    let w = Arc::new(Worker::default());
    let end = persist::keep(&keep(&p, &s, &w, &CancellationToken::new()))
        .await
        .expect("keep");
    assert_eq!((end.state, end.rounds), (State::Finished, 3), "{end:?}");
    assert_eq!(end.why.as_deref(), Some("40 is as far as it goes"));
    assert_eq!(end.until, g.until, "nothing it did moved its time");
    assert!(end.worked > 0.0 && end.ended_at.is_some());

    let a = Archive::open(&p.state).await.expect("open");
    // Each cycle began with what the one before had reached.
    let best = end.best.clone().expect("best");
    let line = a.lineage(&best).await.expect("lineage");
    assert_eq!(line.len(), 3, "{line:?}");
    assert_eq!(line[2].measurements[0].mean(), Some(40.0));
    // It hears what it noted, and the goal is what was asked for.
    let said = a.said(&g.id, 10).await.expect("said");
    assert_eq!(said.len(), 3);
    let heard = s.heard.lock().expect("lock").join("|");
    assert!(heard.contains("You noted: there is more in it"), "{heard}");
    let cycles = a.cycles().await.expect("cycles");
    assert!(
        cycles
            .iter()
            .all(|c| c.objective == "Raise it as far as it goes")
    );
    a.close().await;
    // The project is the user's to change.
    let is = std::fs::read_to_string(p.repo.join("score.txt")).expect("read");
    assert_eq!(is, "10");
    // It ended: a new goal takes its place.
    set(&p).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_target_that_is_reached_ends_it() {
    let p = place(Some(30.0));
    set(&p).await;
    let (s, w) = (Scripted::default(), Arc::new(Worker::default()));
    let end = persist::keep(&keep(&p, &s, &w, &CancellationToken::new()))
        .await
        .expect("keep");
    assert_eq!(end.state, State::Finished);
    assert!(end.why.expect("why").contains("The target is reached with"));
    assert_eq!(w.began.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_word_wakes_it_and_moves_no_deadline() {
    let p = place(None);
    let g = set(&p).await;
    let s = Scripted::new(&[
        Next::Rest {
            // Longer than this test waits.
            minutes: 240,
            say: say("waiting for the release"),
        },
        Next::Ask {
            say: say("may the score be a fraction?"),
        },
        Next::Finished { say: say("done") },
    ]);
    let w = Arc::new(Worker::default());
    let stop = CancellationToken::new();
    let mut k = keep(&p, &s, &w, &stop);
    k.pace.minute = Duration::from_secs(60);
    let tell = async {
        until("it rests", async || now(&p).await.state == State::Resting).await;
        let asked = s.asked.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            s.asked.load(Ordering::SeqCst),
            asked,
            "no model call while it rests"
        );
        let r = now(&p).await;
        assert_eq!(r.why.as_deref(), Some("waiting for the release"));
        assert!(r.rest_until.is_some());
        let a = Archive::open(&p.state).await.expect("open");
        // A second one at the same goal is refused.
        let e = persist::keep(&k).await.expect_err("held");
        assert!(e.to_string().contains("already worked on"), "{e}");
        a.tell_goal("the release is out").await.expect("tell");
        a.close().await;
    };
    let (end, ()) = tokio::join!(persist::keep(&k), tell);
    let end = end.expect("keep");
    // Then it asked, and works no more until it has an answer.
    assert_eq!(end.state, State::Asks);
    assert_eq!(end.why.as_deref(), Some("may the score be a fraction?"));
    assert_eq!(end.until, g.until);
    let heard = s.heard.lock().expect("lock").join("|");
    assert!(
        heard.contains("The user said: the release is out"),
        "{heard}"
    );
    let a = Archive::open(&p.state).await.expect("open");
    let g2 = a.tell_goal("no").await.expect("tell");
    assert_eq!((g2.state, g2.until), (State::Working, g.until));
    let end = persist::keep(&k).await.expect("keep");
    assert_eq!(end.state, State::Finished);
    // A word after its answer is a new turn, on the same goal.
    let g3 = a.tell_goal("try once more").await.expect("tell");
    a.close().await;
    assert_eq!((g3.state, &g3.id), (State::Working, &g.id));
    assert!(g3.until > g.until && g3.worked < 0.01);
    assert_eq!(g3.best, end.best);
}

#[tokio::test(flavor = "multi_thread")]
async fn paused_it_stops_at_once_and_goes_on_with_the_same_idea() {
    let p = place(None);
    let g = set(&p).await;
    let s = Scripted::new(&[Next::Finished { say: say("done") }]);
    let w = Arc::new(Worker::default());
    w.slow.store(true, Ordering::SeqCst);
    let stop = CancellationToken::new();
    let k = keep(&p, &s, &w, &stop);
    let pause = async {
        until("an experiment", async || {
            w.began.load(Ordering::SeqCst) == 1
        })
        .await;
        let a = Archive::open(&p.state).await.expect("open");
        a.edit_goal("Raise it a little").await.expect("edit");
        a.pause_goal().await.expect("pause");
        a.close().await;
    };
    let (end, ()) = tokio::join!(persist::keep(&k), pause);
    assert_eq!(end.expect("keep").state, State::Paused);
    let a = Archive::open(&p.state).await.expect("open");
    let c = &a.candidates(None).await.expect("candidates")[0];
    assert_eq!(c.status, "interrupted");
    // Half a change teaches nothing.
    let l = a.knowledge(20).await.expect("lessons");
    assert!(l.iter().all(|l| !l.statement.contains("raise")), "{l:?}");
    let back = a.resume_goal().await.expect("resume");
    a.close().await;
    assert_eq!((back.state, back.until), (State::Working, g.until));

    w.slow.store(false, Ordering::SeqCst);
    let end = persist::keep(&k).await.expect("keep");
    assert_eq!((end.state, end.rounds), (State::Finished, 2));
    assert_eq!(end.objective, "Raise it a little");
    let a = Archive::open(&p.state).await.expect("open");
    let all = a.candidates(None).await.expect("candidates");
    a.close().await;
    assert_eq!(all[0].hypothesis, all[1].hypothesis);
    assert_eq!(all[1].status, "preserved");

    // Ctrl+C pauses as well.
    let a = Archive::open(&p.state).await.expect("open");
    a.tell_goal("more").await.expect("tell");
    a.close().await;
    w.slow.store(true, Ordering::SeqCst);
    let ctrl_c = async {
        until("an experiment", async || {
            w.began.load(Ordering::SeqCst) == 3
        })
        .await;
        stop.cancel();
    };
    let (end, ()) = tokio::join!(persist::keep(&k), ctrl_c);
    assert_eq!(end.expect("keep").state, State::Paused);
}

#[tokio::test(flavor = "multi_thread")]
async fn at_its_deadline_only_what_is_under_way_ends() {
    let p = place(None);
    set(&p).await;
    let s = Scripted::default();
    let w = Arc::new(Worker::default());
    w.slow.store(true, Ordering::SeqCst);
    let stop = CancellationToken::new();
    let k = keep(&p, &s, &w, &stop);
    // The cycle was given its end before; so it has to be a goal that ends.
    turn_clock(&p, "until", 0).await;
    let end = persist::keep(&k).await.expect("keep");
    assert_eq!((end.state, end.rounds), (State::Incomplete, 0));
    assert_eq!(w.began.load(Ordering::SeqCst), 0);

    let a = Archive::open(&p.state).await.expect("open");
    a.tell_goal("go on").await.expect("tell");
    a.close().await;
    turn_clock(&p, "until", -1).await;
    // 59 seconds of that minute are gone.
    let soon = async {
        until("an experiment", async || {
            w.began.load(Ordering::SeqCst) == 1
        })
        .await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        w.slow.store(false, Ordering::SeqCst);
    };
    {
        use sqlx::Connection;
        let db = config::dir(&p.state).join("archive.db");
        let mut c = sqlx::SqliteConnection::connect(&format!("sqlite://{}", db.display()))
            .await
            .expect("connect");
        let t = chrono::Utc::now() + chrono::Duration::milliseconds(1200);
        sqlx::query("UPDATE goals SET until = ?")
            .bind(t.to_rfc3339())
            .execute(&mut c)
            .await
            .expect("update");
        c.close().await.expect("close");
    }
    let (end, ()) = tokio::join!(persist::keep(&k), soon);
    let end = end.expect("keep");
    assert_eq!((end.state, end.rounds), (State::Incomplete, 1), "{end:?}");
    assert!(end.why.expect("why").contains("24 hours are over"));
    assert!(end.best.is_some(), "the experiment under way was judged");
    assert_eq!(w.began.load(Ordering::SeqCst), 1, "and none begun after it");
}

#[tokio::test(flavor = "multi_thread")]
async fn cut_off_it_is_taken_up_again_with_its_time() {
    let p = place(None);
    let g = set(&p).await;
    let (_, waits) = persist::look(&p.state).await.expect("look").expect("goal");
    assert!(waits, "nobody works on it yet");
    let w = Arc::new(Worker::default());
    w.slow.store(true, Ordering::SeqCst);
    let stop = CancellationToken::new();
    {
        let s = Scripted::default();
        let k = keep(&p, &s, &w, &stop);
        // Whoever worked on it is gone without a word.
        tokio::select! {
            _ = persist::keep(&k) => panic!("it ended"),
            () = until("an experiment", async || w.began.load(Ordering::SeqCst) == 1) => {}
        }
    }
    let (_, waits) = persist::look(&p.state).await.expect("look").expect("goal");
    assert!(!waits, "it was heard of a moment ago");
    turn_clock(&p, "seen_at", 2).await;
    let (_, waits) = persist::look(&p.state).await.expect("look").expect("goal");
    assert!(waits);
    w.slow.store(false, Ordering::SeqCst);
    let s = Scripted::new(&[Next::Finished { say: say("done") }]);
    let end = persist::keep(&keep(&p, &s, &w, &stop)).await.expect("keep");
    assert_eq!((end.state, end.until), (State::Finished, g.until));
    let a = Archive::open(&p.state).await.expect("open");
    let cycles = a.cycles().await.expect("cycles");
    a.close().await;
    assert_eq!(cycles.len(), 2);
    assert_eq!(cycles[1].stop.as_deref(), Some("interrupted"));

    // One whose time ran out while nobody could work on it has ended.
    let a = Archive::open(&p.state).await.expect("open");
    a.tell_goal("more").await.expect("tell");
    a.close().await;
    turn_clock(&p, "until", 1).await;
    let (g, waits) = persist::look(&p.state).await.expect("look").expect("goal");
    assert_eq!((g.state, waits), (State::Incomplete, false));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_fails_is_tried_again_later_and_then_asked_about() {
    let p = place(None);
    set(&p).await;
    let s = Scripted::default();
    *s.fails.lock().expect("lock") = vec!["the model is busy".into(); 6];
    let w = Arc::new(Worker::default());
    let stop = CancellationToken::new();
    let end = persist::keep(&keep(&p, &s, &w, &stop)).await.expect("keep");
    assert_eq!(end.state, State::Asks);
    assert_eq!(end.why.as_deref(), Some("the model is busy"));
    assert_eq!(s.asked.load(Ordering::SeqCst), 6);

    // At the limit of a plan it rests until that ends, however often.
    *s.fails.lock().expect("lock") = vec!["Usage limit reached".into()];
    let a = Archive::open(&p.state).await.expect("open");
    a.resume_goal().await.expect("resume");
    let k = keep(&p, &s, &w, &stop);
    let clear = async {
        until("it rests", async || now(&p).await.state == State::Resting).await;
        let g = now(&p).await;
        assert_eq!(g.rest_until.expect("until").timestamp(), 4_000_000_000);
        assert!(g.why.expect("why").contains("limit"));
        a.clear_goal().await.expect("clear");
    };
    let (end, ()) = tokio::join!(persist::keep(&k), clear);
    assert!(end.expect_err("gone").to_string().contains("no goal"));
    assert!(a.goal().await.expect("goal").is_none());
    let long = a.set_goal(&"x".repeat(4001)).await.expect_err("long");
    assert!(long.to_string().contains("4000"), "{long}");
    a.close().await;
    assert!(Path::new(&p.repo).is_dir());
}
