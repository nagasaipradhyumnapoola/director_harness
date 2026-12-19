//! The local API end to end, over a real loopback socket: authentication,
//! DNS-rebinding protection, projects, tasks, event replay by cursor, the
//! WebSocket stream, and the Advisor's explicit handoff.

use std::path::{Path, PathBuf};

use director_contracts::{BudgetLimits, GoalContract, TaskState};
use director_core::advisor::{Handoff, HandoffKind, Thread};
use director_core::{Journal, Kernel};
use director_server::{Config, PROTOCOL, TOKEN_PROTOCOL, bind, serve};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

struct Running {
    base: String,
    port: u16,
    token: String,
    home: PathBuf,
    _tmp: tempfile::TempDir,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
    }
}

async fn start() -> Running {
    let tmp = tempfile::tempdir().expect("tmp");
    let home = tmp.path().join("home");
    let (listener, state) = bind(Config {
        home: home.clone(),
        exe: "director-not-used".into(),
        addr: "127.0.0.1:0".parse().expect("addr"),
        keys: Some(std::sync::Arc::new(
            director_providers::keys::MemoryKeys::default(),
        )),
    })
    .await
    .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        serve(listener, state, async {
            let _ = rx.await;
        })
        .await
        .expect("serve");
    });
    let token = std::fs::read_to_string(home.join("server").join("token")).expect("token");
    Running {
        base: format!("http://127.0.0.1:{port}/api/v1"),
        port,
        token,
        home,
        _tmp: tmp,
        stop: Some(tx),
    }
}

impl Running {
    async fn get(&self, path: &str) -> (u16, Value) {
        let r = reqwest::Client::new()
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await
            .expect("get");
        let code = r.status().as_u16();
        (code, r.json().await.unwrap_or(Value::Null))
    }

    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let r = reqwest::Client::new()
            .post(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .expect("post");
        let code = r.status().as_u16();
        (code, r.json().await.unwrap_or(Value::Null))
    }

    async fn add_project(&self, repo: &Path) -> String {
        let (code, p) = self.post("/projects", json!({"repo": repo})).await;
        assert_eq!(code, 200, "{p}");
        p["id"].as_str().expect("id").to_owned()
    }

    fn state_dir(&self, repo: &Path) -> PathBuf {
        director_core::home::project_state_dir(&self.home, repo)
    }
}

#[tokio::test]
async fn every_route_but_health_needs_the_token_and_a_loopback_host() {
    let s = start().await;
    let c = reqwest::Client::new();
    let r = c
        .get(format!("{}/health", s.base))
        .send()
        .await
        .expect("health");
    assert_eq!(r.status().as_u16(), 200);
    let r = c
        .get(format!("{}/projects", s.base))
        .send()
        .await
        .expect("get");
    assert_eq!(r.status().as_u16(), 401);
    let r = c
        .get(format!("{}/projects", s.base))
        .bearer_auth("0".repeat(64))
        .send()
        .await
        .expect("get");
    assert_eq!(r.status().as_u16(), 401);
    assert_eq!(s.get("/projects").await, (200, json!([])));
    // A page on another domain that resolves to 127.0.0.1 sends its own Host.
    let r = c
        .get(format!("{}/projects", s.base))
        .bearer_auth(&s.token)
        .header(
            reqwest::header::HOST,
            format!("attacker.example:{}", s.port),
        )
        .send()
        .await
        .expect("get");
    assert_eq!(r.status().as_u16(), 421);
    // The discovery file names the port and never the token.
    let info = std::fs::read_to_string(s.home.join("server").join("server.json")).expect("info");
    assert!(info.contains(&s.port.to_string()) && !info.contains(&s.token));
}

#[tokio::test]
async fn projects_tasks_and_events_replay_from_a_cursor() {
    let s = start().await;
    let repo = s._tmp.path().join("app");
    std::fs::create_dir_all(&repo).expect("mkdir");
    let id = s.add_project(&repo).await;
    let (_, list) = s.get("/projects").await;
    assert_eq!(list[0]["name"], "app");
    assert_eq!(s.get("/projects/nope/tasks").await.0, 404);

    // A task recorded the way `director run` records one.
    let journal = Journal::open(&s.state_dir(&repo).join("director.db"))
        .await
        .expect("journal");
    let mut k = Kernel::start(
        journal,
        GoalContract::from_objective("add pagination", Vec::new()),
        "mock/scripted",
        BudgetLimits::default(),
        None,
    )
    .await
    .expect("kernel");
    k.transition(TaskState::Understanding, "reading")
        .await
        .expect("transition");

    let (code, tasks) = s.get(&format!("/projects/{id}/tasks")).await;
    assert_eq!(code, 200);
    assert_eq!(tasks[0]["objective"], "add pagination");
    assert_eq!(tasks[0]["state"], "UNDERSTANDING");
    let task_id = tasks[0]["id"].as_str().expect("id");
    let (code, t) = s.get(&format!("/projects/{id}/tasks/{task_id}")).await;
    assert_eq!(code, 200);
    assert_eq!(t["goal"]["user_objective"], "add pagination");

    let (_, all) = s.get(&format!("/projects/{id}/events")).await;
    let events = all["events"].as_array().expect("events");
    assert!(events.len() >= 2, "{all}");
    let first = events[0]["cursor"].as_i64().expect("cursor");
    let last = all["cursor"].as_i64().expect("cursor");
    assert!(last > first);
    let (_, rest) = s.get(&format!("/projects/{id}/events?after={first}")).await;
    assert_eq!(
        rest["events"].as_array().expect("rest").len(),
        events.len() - 1
    );
    let (_, none) = s.get(&format!("/projects/{id}/events?after={last}")).await;
    assert!(none["events"].as_array().expect("none").is_empty());
    assert_eq!(none["cursor"], last);

    let (_, island) = s.get("/status").await;
    assert_eq!(island["working"], 1);
    assert_eq!(island["top"]["objective"], "add pagination");
}

#[tokio::test]
async fn the_stream_sends_status_and_resumes_events_after_a_cursor() {
    let s = start().await;
    let repo = s._tmp.path().join("app");
    std::fs::create_dir_all(&repo).expect("mkdir");
    let id = s.add_project(&repo).await;
    let journal = Journal::open(&s.state_dir(&repo).join("director.db"))
        .await
        .expect("journal");
    let _k = Kernel::start(
        journal,
        GoalContract::from_objective("stream me", Vec::new()),
        "mock/scripted",
        BudgetLimits::default(),
        None,
    )
    .await
    .expect("kernel");

    let connect = |after: i64, token: String| {
        let url = format!(
            "ws://127.0.0.1:{}/api/v1/stream?project={id}&after={after}",
            s.port
        );
        async move {
            let mut req = url.into_client_request().expect("request");
            req.headers_mut().insert(
                "Sec-WebSocket-Protocol",
                format!("{PROTOCOL}, {TOKEN_PROTOCOL}{token}")
                    .parse()
                    .expect("header"),
            );
            tokio_tungstenite::connect_async(req).await
        }
    };
    assert!(
        connect(0, "f".repeat(64)).await.is_err(),
        "a wrong token must not connect"
    );

    let (mut ws, resp) = connect(0, s.token.clone()).await.expect("connect");
    assert_eq!(
        resp.headers()
            .get("Sec-WebSocket-Protocol")
            .and_then(|v| v.to_str().ok()),
        Some(PROTOCOL)
    );
    let mut cursors = Vec::new();
    let mut saw_status = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while (!saw_status || cursors.is_empty()) && tokio::time::Instant::now() < deadline {
        let Ok(Some(Ok(msg))) =
            tokio::time::timeout(std::time::Duration::from_secs(5), ws.next()).await
        else {
            break;
        };
        let Ok(text) = msg.to_text() else { continue };
        let v: Value = serde_json::from_str(text).expect("json");
        match v["type"].as_str() {
            Some("event") => cursors.push(v["cursor"].as_i64().expect("cursor")),
            Some("status") => saw_status = true,
            _ => {}
        }
    }
    assert!(saw_status, "no status message");
    assert!(!cursors.is_empty(), "no events");
    let last = *cursors.last().expect("last");
    drop(ws);

    // Reconnecting from the last cursor replays nothing already seen.
    let (mut ws, _) = connect(last, s.token.clone()).await.expect("reconnect");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(1500);
    while tokio::time::Instant::now() < deadline {
        let Ok(Some(Ok(msg))) =
            tokio::time::timeout(std::time::Duration::from_millis(500), ws.next()).await
        else {
            continue;
        };
        if let Ok(text) = msg.to_text() {
            let v: Value = serde_json::from_str(text).expect("json");
            assert_ne!(v["type"], "event", "replayed {v}");
        }
    }
}

#[tokio::test]
async fn sending_a_handoff_needs_confirmation_of_the_exact_text() {
    let s = start().await;
    let repo = s._tmp.path().join("app");
    std::fs::create_dir_all(&repo).expect("mkdir");
    let id = s.add_project(&repo).await;
    let state = s.state_dir(&repo);

    let mut t = Thread::new("mock/scripted", None);
    for (kind, content) in [
        (HandoffKind::CopyPrompt, "Write tests for src/db.rs"),
        (HandoffKind::SendToAgent, "Implement a connection pool"),
    ] {
        t.handoffs.push(Handoff {
            kind,
            title: "x".into(),
            content: content.into(),
            target: Some("codex".into()),
            proposed_at: chrono::Utc::now(),
            applied_at: None,
            applied_to: None,
        });
    }
    director_core::advisor::save(&state, &t).expect("save");

    let (code, th) = s
        .get(&format!("/projects/{id}/advisor/threads/{}", t.id))
        .await;
    assert_eq!(code, 200);
    let sha = th["handoffs"][1]["content_sha256"]
        .as_str()
        .expect("sha")
        .to_owned();

    let apply = |n: usize| format!("/projects/{id}/advisor/threads/{}/handoffs/{n}/apply", t.id);
    let (code, v) = s.post(&apply(1), json!({})).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["text"], "Write tests for src/db.rs");

    let (code, _) = s.post(&apply(2), json!({})).await;
    assert_eq!(code, 409, "unconfirmed");
    let (code, _) = s
        .post(
            &apply(2),
            json!({"confirm": true, "content_sha256": "0".repeat(64)}),
        )
        .await;
    assert_eq!(code, 409, "confirmed, but for other text");
    let (code, _) = s
        .post(
            &apply(2),
            json!({"confirm": true, "content_sha256": sha, "agent": "--full"}),
        )
        .await;
    assert_eq!(code, 400, "an agent that reads as a flag");
    // None of the refusals recorded anything.
    let after = director_core::advisor::load(&state, &t.id).expect("load");
    assert!(after.handoffs[1].applied_at.is_none());
    assert_eq!(s.post(&apply(9), json!({})).await.0, 404);
}

#[tokio::test]
async fn connecting_a_model_stores_the_key_and_never_returns_it() {
    let s = start().await;
    let (code, v) = s
        .post(
            "/providers/connect",
            json!({"preset": "anthropic", "account": "work", "default_model": "claude-opus-5-5",
                   "key": "sk-ant-SECRET-123"}),
        )
        .await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["model_ref"], "work@anthropic/claude-opus-5-5");
    assert_eq!(v["key"], "keychain (work)");
    assert!(!v.to_string().contains("SECRET"));
    let (_, p) = s.get("/providers").await;
    assert!(!p.to_string().contains("SECRET"));
    assert_eq!(p["accounts"][0]["name"], "work");
    let accounts = std::fs::read_to_string(director_providers::accounts::Accounts::path(&s.home))
        .unwrap_or_default();
    assert!(!accounts.contains("SECRET"), "keys stay out of files");

    for bad in [
        json!({"preset": "nope"}),
        json!({"preset": "openai", "account": "a b"}),
        json!({"preset": "openai-compatible", "base_url": "file:///etc/passwd"}),
        json!({"preset": "openai", "default_model": "--flag x"}),
        json!({"preset": "openai", "key": "line\nbreak"}),
    ] {
        assert_eq!(
            s.post("/providers/connect", bad.clone()).await.0,
            400,
            "{bad}"
        );
    }
}

#[tokio::test]
async fn the_time_machine_checkpoints_lists_and_restores() {
    let s = start().await;
    let repo = s._tmp.path().join("site");
    std::fs::create_dir_all(&repo).expect("mkdir");
    std::fs::write(repo.join("index.html"), "<h1>v1</h1>\n").expect("write");
    let id = s.add_project(&repo).await;

    let (code, empty) = s.get(&format!("/projects/{id}/versions")).await;
    assert_eq!((code, &empty["initialized"]), (200, &json!(false)));

    // The first checkpoint starts the history.
    let (code, first) = s
        .post(
            &format!("/projects/{id}/versions"),
            json!({"message": "first"}),
        )
        .await;
    assert_eq!(code, 200, "{first}");
    let v1 = first["version"].as_str().expect("id").to_owned();

    std::fs::write(repo.join("index.html"), "<h1>v2</h1>\n").expect("write");
    let (_, list) = s.get(&format!("/projects/{id}/versions")).await;
    assert_eq!(list["unsaved"]["modified"], json!(["index.html"]));
    assert_eq!(list["versions"][0]["version"]["kind"], "baseline");
    assert_eq!(list["versions"][0]["verification"]["state"], "unverified");
    s.post(
        &format!("/projects/{id}/versions"),
        json!({"message": "second"}),
    )
    .await;
    let (_, list) = s.get(&format!("/projects/{id}/versions")).await;
    assert_eq!(list["versions"].as_array().map(Vec::len), Some(2));
    assert_eq!(list["versions"][0]["head"], true);

    let (code, shown) = s
        .get(&format!("/projects/{id}/versions/{}", &v1[..12]))
        .await;
    assert_eq!((code, &shown["files"]), (200, &json!(["index.html"])));
    assert_eq!(s.get(&format!("/projects/{id}/versions/zzzz")).await.0, 404);

    let (code, r) = s
        .post(&format!("/projects/{id}/versions/{v1}/restore"), json!({}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(
        std::fs::read_to_string(repo.join("index.html")).expect("read"),
        "<h1>v1</h1>\n"
    );
    let (code, _) = s
        .post(
            &format!("/projects/{id}/versions/{v1}/restore"),
            json!({"paths": ["missing.txt"]}),
        )
        .await;
    assert_eq!(code, 404);
}

#[tokio::test]
async fn the_orchestrator_board_is_read_and_steered_without_writing_code() {
    let s = start().await;
    let repo = s._tmp.path().join("svc");
    std::fs::create_dir_all(&repo).expect("mkdir");
    let id = s.add_project(&repo).await;
    let base = format!("/projects/{id}/orchestrator");

    // A project that never used the Orchestrator: defaults, nothing made.
    let (code, empty) = s.get(&base).await;
    assert_eq!(code, 200, "{empty}");
    assert_eq!(empty["settings"]["enabled"], false);
    assert_eq!(empty["items"], json!([]));
    assert!(
        !director_orchestrator::dir(&s.state_dir(&repo))
            .join("board.db")
            .exists()
    );

    let (code, on) = s
        .post(&format!("{base}/control"), json!({"action": "enable"}))
        .await;
    assert_eq!((code, &on["settings"]["enabled"]), (200, &json!(true)));
    let (code, _) = s
        .post(&format!("{base}/control"), json!({"action": "pause"}))
        .await;
    assert_eq!(code, 200);
    let (code, bad) = s
        .post(&format!("{base}/control"), json!({"action": "rm -rf"}))
        .await;
    assert_eq!(code, 400, "{bad}");

    // An item planned by the user, then cancelled from the app.
    let board = director_orchestrator::Board::open(&s.state_dir(&repo))
        .await
        .expect("board");
    let made = board
        .add_items(
            &[director_orchestrator::NewItem {
                title: "docs".into(),
                objective: "Write the docs".into(),
                checks: vec!["echo ok".into()],
                ..Default::default()
            }],
            "user",
            None,
            0,
            10,
        )
        .await
        .expect("plan");
    let item = &made[0].id;
    let (code, nope) = s
        .post(&format!("{base}/items/{item}/approve"), json!({}))
        .await;
    assert_eq!(code, 409, "not waiting for approval: {nope}");
    let (code, done) = s
        .post(&format!("{base}/items/{item}/cancel"), json!({}))
        .await;
    assert_eq!((code, &done["status"]), (200, &json!("cancelled")));
    let (code, _) = s
        .post(&format!("{base}/items/{item}/delete"), json!({}))
        .await;
    assert_eq!(code, 400);

    let (code, _) = s
        .post(&format!("{base}/say"), json!({"message": "Keep it small"}))
        .await;
    assert_eq!(code, 200);
    let (_, view) = s.get(&base).await;
    assert_eq!(view["settings"]["paused"], true);
    assert_eq!(view["items"][0]["status"], "cancelled");
    assert!(
        view["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .any(|m| m["from"] == "user" && m["body"] == "Keep it small")
    );
    let kinds: Vec<&str> = view["events"]
        .as_array()
        .expect("events")
        .iter()
        .filter_map(|e| e["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"user_intervention") && kinds.contains(&"user_message"));
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

impl Running {
    async fn terminal(&self, project: &str, id: &str, after: u64) -> Option<Socket> {
        let url = format!(
            "ws://127.0.0.1:{}/api/v1/projects/{project}/terminals/{id}/attach?after={after}",
            self.port
        );
        let mut req = url.into_client_request().expect("request");
        req.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            format!("{PROTOCOL}, {TOKEN_PROTOCOL}{}", self.token)
                .parse()
                .expect("header"),
        );
        tokio_tungstenite::connect_async(req)
            .await
            .ok()
            .map(|c| c.0)
    }
}

/// Reads a terminal until `done`, given its output and the last JSON message.
async fn read_terminal(
    ws: &mut Socket,
    done: impl Fn(&str, &Value) -> bool,
) -> (String, u64, Value) {
    use tokio_tungstenite::tungstenite::Message;
    let (mut out, mut bytes, mut told) = (String::new(), 0, Value::Null);
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while !done(&out, &told) {
            match ws.next().await {
                Some(Ok(Message::Binary(b))) => {
                    bytes += b.len() as u64;
                    out.push_str(&String::from_utf8_lossy(&b));
                }
                Some(Ok(Message::Text(t))) => told = serde_json::from_str(&t).expect("json"),
                Some(Ok(_)) => {}
                e => panic!("{e:?} after {out:?} and {told}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("waited for more than {out:?} and {told}"));
    (out, bytes, told)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_goes_on_without_its_client() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    let s = start().await;
    let repo = tempfile::tempdir().expect("repo");
    let other = tempfile::tempdir().expect("other");
    std::fs::write(repo.path().join("kept-here.txt"), "x").expect("write");
    let id = s.add_project(repo.path()).await;
    let elsewhere = s.add_project(other.path()).await;

    let (code, l) = s.get("/terminals/launchers").await;
    assert_eq!(code, 200, "{l}");
    assert!(!l["shells"].as_array().expect("shells").is_empty());
    let sh = if cfg!(windows) { "cmd" } else { "sh" };
    let size = |v: Value| {
        let mut v = v;
        v["cols"] = json!(100);
        v["rows"] = json!(30);
        v
    };
    let path = format!("/projects/{id}/terminals");
    for bad in [
        json!({"shell": "C:/evil.exe"}),
        json!({"agent": "no-such-agent"}),
        json!({"host": "--help"}),
        json!({"shell": sh, "memory_mb": 8}),
    ] {
        let (code, v) = s.post(&path, size(bad)).await;
        assert_eq!(code, 400, "{v}");
    }
    let (code, t) = s
        .post(&path, size(json!({"shell": sh, "memory_mb": 4096})))
        .await;
    assert_eq!(code, 200, "{t}");
    assert_eq!(t["memory_limit"], 4096_u64 * 1024 * 1024, "{t}");
    let term = t["id"].as_str().expect("id").to_owned();

    // What it uses is seen, with this computer's memory.
    let (code, load) = s.get("/terminals/load").await;
    assert_eq!(code, 200, "{load}");
    assert!(
        load["terminals"][&term]["processes"].as_u64() >= Some(1),
        "{load}"
    );
    assert!(
        load["computer"]["memory_total"].as_u64() > Some(0),
        "{load}"
    );

    // It starts in the project's folder.
    let mut ws = s.terminal(&id, &term, 0).await.expect("attach");
    let list: &[u8] = if cfg!(windows) { b"dir /b\r" } else { b"ls\r" };
    ws.send(Message::Binary(list.to_vec().into()))
        .await
        .expect("type");
    ws.send(Message::Text(
        json!({"cols": 90, "rows": 20}).to_string().into(),
    ))
    .await
    .expect("resize");
    let (_, seen, _) = read_terminal(&mut ws, |out, _| out.contains("kept-here.txt")).await;
    ws.send(Message::Binary(b"echo while-away\r".to_vec().into()))
        .await
        .expect("type");
    drop(ws);

    // Another project does not see it, and coming back shows what was missed.
    assert_eq!(
        s.get(&format!("/projects/{elsewhere}/terminals")).await.1,
        json!([])
    );
    assert!(s.terminal(&elsewhere, &term, 0).await.is_none());
    let close = format!("/projects/{elsewhere}/terminals/{term}/close");
    assert_eq!(s.post(&close, json!({})).await.0, 404);
    let mut ws = s.terminal(&id, &term, seen).await.expect("attach again");
    read_terminal(&mut ws, |out, _| out.contains("while-away")).await;

    // A second window takes it over, and the first is told.
    let mut second = s.terminal(&id, &term, 0).await.expect("second");
    read_terminal(&mut ws, |_, told| told["type"] == "taken_over").await;
    second
        .send(Message::Binary(b"exit 3\r".to_vec().into()))
        .await
        .expect("type");
    let (_, _, told) = read_terminal(&mut second, |_, told| told["type"] == "ended").await;
    assert_eq!(told["code"], 3, "{told}");
    let (_, all) = s.get("/terminals").await;
    assert_eq!(all[0]["running"], false, "{all}");
    assert_eq!(
        s.post(&format!("{path}/{term}/close"), json!({})).await.0,
        200
    );
    assert_eq!(s.get(&path).await.1, json!([]));
}

#[tokio::test]
async fn a_secret_reaches_the_terminal_and_nothing_else() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    let s = start().await;
    let repo = tempfile::tempdir().expect("repo");
    let id = s.add_project(repo.path()).await;
    let path = format!("/projects/{id}/secrets");
    let value = "not-for-anyone-else";

    let (code, v) = s.post(&path, json!({"name": "A B", "value": "x"})).await;
    assert_eq!(code, 400, "{v}");
    let body = json!({"name": "MY_TOKEN", "value": value});
    assert_eq!(s.post(&path, body).await.0, 200);
    let (_, listed) = s.get(&path).await;
    assert_eq!(
        listed["secrets"],
        json!([{"name": "MY_TOKEN", "agents": false, "checks": false, "machines": false}])
    );

    let sh = if cfg!(windows) { "cmd" } else { "sh" };
    let terminals = format!("/projects/{id}/terminals");
    let shell = json!({"shell": sh, "cols": 100, "rows": 30});
    let (code, t) = s.post(&terminals, shell.clone()).await;
    assert_eq!(code, 200, "{t}");
    let term = t["id"].as_str().expect("id").to_owned();
    let mut ws = s.terminal(&id, &term, 0).await.expect("attach");
    let show: &[u8] = if cfg!(windows) {
        b"echo [%MY_TOKEN%]\r"
    } else {
        b"echo [$MY_TOKEN]\r"
    };
    ws.send(Message::Binary(show.to_vec().into()))
        .await
        .expect("type");
    let want = format!("[{value}]");
    read_terminal(&mut ws, |out, _| out.contains(&want)).await;
    s.post(&format!("{terminals}/{term}/close"), json!({}))
        .await;

    // Not in any file, the project's or Director's.
    let mut dirs = vec![repo.path().to_path_buf(), s.home.clone()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).expect("read").flatten() {
            if e.path().is_dir() {
                dirs.push(e.path());
            } else if let Ok(b) = std::fs::read(e.path()) {
                let held = b.windows(value.len()).any(|w| w == value.as_bytes());
                assert!(!held, "{} holds it", e.path().display());
            }
        }
    }

    let remove = format!("{path}/MY_TOKEN/remove");
    assert_eq!(s.post(&remove, json!({})).await.0, 200);
    assert_eq!(s.post(&remove, json!({})).await.0, 404);
    assert_eq!(s.get(&path).await.1["secrets"], json!([]));
}

#[tokio::test]
async fn files_are_read_and_written_inside_the_project_only() {
    let s = start().await;
    let tmp = tempfile::tempdir().expect("tmp");
    let repo = tmp.path().join("app");
    std::fs::create_dir_all(repo.join("src")).expect("mkdir");
    std::fs::write(tmp.path().join("private.txt"), "private").expect("write");
    std::fs::write(repo.join("Readme.md"), "# hi").expect("write");
    let id = s.add_project(&repo).await;
    let files = format!("/projects/{id}/files");
    let content = format!("{}{files}/content", s.base);
    let client = reqwest::Client::new();
    let get = async |path: &str| {
        let r = client
            .get(&content)
            .query(&[("path", path)])
            .bearer_auth(&s.token)
            .send()
            .await
            .expect("get");
        (r.status().as_u16(), r.bytes().await.expect("bytes"))
    };
    let put = async |path: &str, replace: &str, bytes: Vec<u8>| {
        let r = client
            .post(&content)
            .query(&[("path", path), ("replace", replace)])
            .bearer_auth(&s.token)
            .body(bytes)
            .send()
            .await
            .expect("post");
        r.status().as_u16()
    };

    let (code, v) = s.get(&files).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v[0], json!({"name": "src", "kind": "dir", "size": 0}));
    assert_eq!(
        v[1],
        json!({"name": "Readme.md", "kind": "file", "size": 4})
    );

    // More than the usual limit of a request, and not text.
    let bytes: Vec<u8> = (0..=255u8).cycle().take(3_000_000).collect();
    assert_eq!(put("src/a b.bin", "false", bytes.clone()).await, 200);
    assert_eq!(get("src/a b.bin").await, (200, bytes.into()));
    assert_eq!(put("src/a b.bin", "false", vec![1]).await, 400);
    assert_eq!(get("src/a b.bin").await.1.len(), 3_000_000);
    assert_eq!(put("src/a b.bin", "true", vec![1]).await, 200);
    assert_eq!(get("src/a b.bin").await.1.as_ref(), [1]);
    let (_, v) = s.get(&format!("{files}?path=src")).await;
    assert_eq!(
        v.as_array().map(Vec::len),
        Some(1),
        "nothing left over: {v}"
    );

    // Folders an upload goes into are made; a file is no folder.
    assert_eq!(put("new/deeper/c.txt", "false", b"c".to_vec()).await, 200);
    assert_eq!(get("new/deeper/c.txt").await.1.as_ref(), b"c");
    assert_eq!(put("Readme.md/x", "false", b"x".to_vec()).await, 400);
    // Larger than a request could be held whole: streamed both ways.
    let big: Vec<u8> = (0..=250u8).cycle().take(70 * 1024 * 1024).collect();
    assert_eq!(put("new/big.bin", "false", big.clone()).await, 200);
    let r = client
        .get(&content)
        .query(&[("path", "new/big.bin")])
        .bearer_auth(&s.token)
        .send()
        .await
        .expect("get");
    assert_eq!(r.content_length(), Some(big.len() as u64));
    assert!(
        r.bytes().await.expect("bytes") == big,
        "the same bytes back"
    );
    std::fs::remove_dir_all(repo.join("new")).expect("clean");

    for bad in ["../private.txt", "src/../../private.txt", "src", ""] {
        assert_eq!(get(bad).await.0, 400, "{bad}");
    }
    assert_eq!(get("none.txt").await.0, 404);
    assert_eq!(put("../new.txt", "true", vec![1]).await, 400);
    assert!(!tmp.path().join("new.txt").exists());
    if cfg!(windows) {
        assert_eq!(put("Readme.md:hidden", "true", vec![1]).await, 400);
    }
    // Links that came with the repository, one where an upload once put its
    // temporary file.
    #[cfg(unix)]
    {
        let private = tmp.path().join("private.txt");
        for link in ["leak", ".director-upload.notes.txt"] {
            std::os::unix::fs::symlink(&private, repo.join(link)).expect("link");
        }
        assert_eq!(put("notes.txt", "true", b"mine".to_vec()).await, 200);
        assert_eq!(get("notes.txt").await.1.as_ref(), b"mine");
        assert_eq!(put("leak", "true", b"mine".to_vec()).await, 400);
        assert_eq!(get("leak").await.0, 400);
        let kept = std::fs::read_to_string(&private).expect("read");
        assert_eq!(kept, "private");
    }
    // A machine the project is not on.
    let (code, v) = s.get(&format!("{files}?host=box")).await;
    assert_eq!(code, 404, "{v}");
}

/// The Files view's search, renaming and deleting: inside the project only,
/// never git's own folder, and a link goes without what it leads to.
#[tokio::test]
async fn files_are_found_renamed_and_deleted_inside_the_project_only() {
    let s = start().await;
    let tmp = tempfile::tempdir().expect("tmp");
    let repo = tmp.path().join("app");
    std::fs::create_dir_all(repo.join("src/deep")).expect("mkdir");
    std::fs::create_dir_all(repo.join(".git")).expect("mkdir");
    std::fs::write(tmp.path().join("private.txt"), "private").expect("write");
    std::fs::write(repo.join("Readme.md"), "# hi").expect("write");
    std::fs::write(repo.join("src/deep/Parser.rs"), "let PARSER = 1;\n").expect("write");
    let id = s.add_project(&repo).await;
    let files = format!("/projects/{id}/files");

    let (code, v) = s.get(&format!("{files}/search?q=parser")).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["found"], json!([{"path": "src/deep/Parser.rs"}]), "{v}");
    let (_, v) = s
        .get(&format!("{files}/search?q=parser%20%3D&text=true"))
        .await;
    assert_eq!(
        v["found"],
        json!([{"path": "src/deep/Parser.rs", "line": 1, "text": "let PARSER = 1;"}]),
        "{v}"
    );
    assert_eq!(s.get(&format!("{files}/search?q=%20")).await.0, 400);

    let rename = |from: &str, to: &str| json!({"from": from, "to": to});
    let (code, v) = s
        .post(
            &format!("{files}/rename"),
            rename("src/deep/Parser.rs", "src/lexer.rs"),
        )
        .await;
    assert_eq!(code, 200, "{v}");
    assert!(repo.join("src/lexer.rs").exists() && !repo.join("src/deep/Parser.rs").exists());
    for (from, to) in [
        ("src/lexer.rs", "Readme.md"),
        ("src/lexer.rs", "../lexer.rs"),
        ("src/lexer.rs", "src/none/lexer.rs"),
        ("../private.txt", "stolen.txt"),
        (".git", "git"),
        ("", "x"),
        ("src/.", "x"),
        ("none.rs", "x"),
    ] {
        let (code, v) = s.post(&format!("{files}/rename"), rename(from, to)).await;
        assert!(code == 400 || code == 404, "{from} to {to}: {code} {v}");
    }
    assert_eq!(
        std::fs::read_to_string(repo.join("Readme.md")).expect("kept"),
        "# hi"
    );
    // Only the case changes, where names ignore it.
    if cfg!(windows) {
        let (code, v) = s
            .post(&format!("{files}/rename"), rename("Readme.md", "README.md"))
            .await;
        assert_eq!(code, 200, "{v}");
        let (_, v) = s.get(&files).await;
        assert!(v.to_string().contains("README.md"), "{v}");
        let (code, _) = s
            .post(&format!("{files}/remove"), json!({"path": "README.md:x"}))
            .await;
        assert_eq!(code, 400);
    }

    let remove = |path: &str, folder: bool| json!({"path": path, "folder": folder});
    let (code, v) = s
        .post(&format!("{files}/remove"), remove("src", false))
        .await;
    assert_eq!(code, 400, "a folder needs to be said: {v}");
    // Errors name the path in the project, not where it is on this computer.
    assert_eq!(v["error"], "src is a folder", "{v}");
    let (_, v) = s
        .post(
            &format!("{files}/rename"),
            rename("src/lexer.rs", "Readme.md"),
        )
        .await;
    assert_eq!(v["error"], "Readme.md already exists", "{v}");
    for bad in ["../private.txt", ".git", ".git/config", "", "src/.."] {
        let (code, _) = s.post(&format!("{files}/remove"), remove(bad, true)).await;
        assert_eq!(code, 400, "{bad}");
    }
    assert!(tmp.path().join("private.txt").exists() && repo.join(".git").exists());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(tmp.path(), repo.join("src/away")).expect("link");
        let (code, v) = s
            .post(&format!("{files}/remove"), remove("src/away", false))
            .await;
        assert_eq!(code, 200, "{v}");
        assert!(tmp.path().join("private.txt").exists());
    }
    let (code, v) = s
        .post(&format!("{files}/remove"), remove("src", true))
        .await;
    assert_eq!(code, 200, "{v}");
    assert!(!repo.join("src").exists());
    assert!(tmp.path().join("private.txt").exists());
}

/// The Files view colours what git says: changed, new and ignored, a folder
/// by the most of what is in it. Nothing where the repository's own config
/// names a program git would run.
#[tokio::test]
async fn files_show_what_git_says_about_them() {
    let s = start().await;
    let tmp = tempfile::tempdir().expect("tmp");
    let repo = tmp.path().join("app");
    std::fs::create_dir_all(repo.join("src")).expect("mkdir");
    std::fs::create_dir_all(repo.join("build")).expect("mkdir");
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .current_dir(&repo)
            .stdout(std::process::Stdio::null())
            .status()
            .expect("git")
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(repo.join(".gitignore"), "build/\n").expect("write");
    std::fs::write(repo.join("src/kept.rs"), "a").expect("write");
    std::fs::write(repo.join("src/changed.rs"), "b").expect("write");
    git(&["add", "-A"]);
    git(&["commit", "-qm", "one"]);
    std::fs::write(repo.join("src/changed.rs"), "c").expect("write");
    std::fs::write(repo.join("src/new.rs"), "d").expect("write");
    std::fs::write(repo.join("build/out.o"), "e").expect("write");
    let id = s.add_project(&repo).await;
    let files = format!("/projects/{id}/files");
    let git_of = |v: &Value, name: &str| {
        v.as_array()
            .and_then(|a| a.iter().find(|e| e["name"] == name))
            .map(|e| e["git"].clone())
            .unwrap_or_else(|| panic!("{name} in {v}"))
    };

    let (_, src) = s.get(&format!("{files}?path=src")).await;
    assert_eq!(git_of(&src, "kept.rs"), Value::Null, "{src}");
    assert_eq!(git_of(&src, "changed.rs"), "modified", "{src}");
    assert_eq!(git_of(&src, "new.rs"), "untracked", "{src}");
    let (_, top) = s.get(&files).await;
    assert_eq!(git_of(&top, "src"), "modified", "{top}");
    assert_eq!(git_of(&top, "build"), "ignored", "{top}");
    assert_eq!(git_of(&top, ".gitignore"), Value::Null, "{top}");

    git(&["config", "filter.x.clean", "cat"]);
    let (_, top) = s.get(&files).await;
    assert_eq!(git_of(&top, "src"), Value::Null, "{top}");
}
