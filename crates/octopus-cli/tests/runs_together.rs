//! Runs that share a process (ADR-107): each has its own log and its own
//! end, one can be stopped without the others, and they are finished when
//! the server that asked for them is gone.

use std::{path::Path, process::Stdio, sync::Arc, time::Duration};

use axum::{Json, Router, routing::post};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::{Semaphore, mpsc},
    time::timeout,
};

const SOON: Duration = Duration::from_secs(60);

fn program() -> std::path::PathBuf {
    std::env::var_os("OCTOPUS_TEST_BIN")
        .map_or_else(|| env!("CARGO_BIN_EXE_octopus").into(), Into::into)
}

/// A model that says which task asks it, and answers when it is let.
async fn model() -> (String, mpsc::UnboundedReceiver<String>, Arc<Semaphore>) {
    let (asked, asks) = mpsc::unbounded_channel();
    let may = Arc::new(Semaphore::new(0));
    let gate = may.clone();
    let answer = move |Json(v): Json<Value>| {
        let (asked, gate) = (asked.clone(), gate.clone());
        async move {
            let text = v["messages"].to_string();
            let who = ["ann", "ben"].iter().find(|n| text.contains(**n));
            let _ = asked.send(who.copied().unwrap_or("?").to_owned());
            let _pass = gate.acquire().await;
            Json(json!({
                "choices": [{"message": {"role": "assistant", "content": "Done."}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1}
            }))
        }
    };
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}/v1", l.local_addr().expect("addr"));
    let app = Router::new().route("/v1/chat/completions", post(answer));
    tokio::spawn(async move { axum::serve(l, app).await.expect("model") });
    (url, asks, may)
}

struct Runs {
    child: Child,
    to: ChildStdin,
    from: Lines<BufReader<ChildStdout>>,
}

impl Runs {
    fn new(home: &Path) -> Self {
        let mut child = Command::new(program())
            .arg("runs")
            .env("OCTOPUS_HOME", home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("start");
        let to = child.stdin.take().expect("stdin");
        let from = BufReader::new(child.stdout.take().expect("stdout")).lines();
        Self { child, to, from }
    }

    async fn say(&mut self, what: Value) {
        let line = format!("{what}\n");
        self.to.write_all(line.as_bytes()).await.expect("say");
    }

    async fn hear(&mut self) -> Value {
        let line = timeout(SOON, self.from.next_line()).await.expect("in time");
        serde_json::from_str(&line.expect("read").expect("a line")).expect("json")
    }
}

#[tokio::test]
async fn runs_that_share_a_process_do_not_share_their_fate() {
    let tmp = tempfile::tempdir().expect("tmp");
    let home = tmp.path().join("home");
    let (url, mut asks, may) = model().await;
    let mut runs = Runs::new(&home);
    let log = |id: &str| tmp.path().join(format!("{id}.log"));
    let words = |id: &str| std::fs::read_to_string(log(id)).unwrap_or_default();

    // What cannot start says why in its own log, as a program would.
    for (id, args) in [("odd", vec!["run", "--no-such"]), ("other", vec!["agents"])] {
        runs.say(json!({"start": {"id": id, "args": args, "log": log(id)}}))
            .await;
        assert_eq!(runs.hear().await, json!({"ended": id, "code": 2}));
        assert!(words(id).starts_with("error: "), "{}", words(id));
    }

    for id in ["ann", "ben"] {
        let repo = tmp.path().join(id);
        std::fs::create_dir_all(&repo).expect("repo");
        let args = [
            "run".to_owned(),
            format!("--repo={}", repo.display()),
            "--json".into(),
            format!("--task=Say hello to {id}"),
            "--model=openai-compatible/any".into(),
            format!("--base-url={url}"),
        ];
        runs.say(json!({"start": {"id": id, "args": args, "log": log(id)}}))
            .await;
    }
    let mut both = Vec::new();
    for _ in 0..2 {
        both.push(
            timeout(SOON, asks.recv())
                .await
                .expect("asked")
                .expect("who"),
        );
    }
    both.sort();
    assert_eq!(both, ["ann", "ben"], "{}{}", words("ann"), words("ben"));

    // One is stopped. It has no result, and the other goes on.
    runs.say(json!({"stop": {"id": "ann"}})).await;
    assert_eq!(runs.hear().await, json!({"ended": "ann", "code": null}));

    // The server is gone, and what it started is finished.
    let Runs {
        mut child,
        to,
        from,
    } = runs;
    drop((to, from));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(child.try_wait().expect("look").is_none(), "it ended early");
    may.add_permits(100);
    let end = timeout(SOON, child.wait())
        .await
        .expect("ends")
        .expect("end");
    assert!(end.success(), "{end}");
    let result = |id: &str| words(id).lines().any(|l| l.contains(r#""type":"result""#));
    assert!(result("ben") && !result("ann"), "{}", words("ben"));
    for (id, not) in [("ann", "ben"), ("ben", "ann")] {
        assert!(!words(id).contains(&format!("hello to {not}")), "{id}");
    }
}
