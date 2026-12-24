//! Chats with an agent through `director serve` (O-A14, ADR-071). The agent
//! is this test program under the name `opencode`: started as
//! `opencode acp`, it runs the one test whose name has `acp` in it, which
//! then talks ACP over its pipes.

use std::io::{BufRead, Write};
use std::path::Path;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{Value, json};

fn write(v: &Value) {
    let mut o = std::io::stdout().lock();
    writeln!(o, "\n{v}").expect("stdout");
    o.flush().expect("flush");
}

fn text(session: &Value, t: &str) {
    write(
        &json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": session,
        "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}}}}),
    );
}

/// Not a test of its own: the agent, when it is started as one.
#[test]
fn acp() {
    let me = std::env::current_exe().expect("exe");
    if me.file_stem().is_none_or(|n| n != "opencode") {
        return;
    }
    let mut lines = std::io::stdin().lock().lines();
    while let Some(Ok(l)) = lines.next() {
        let m: Value = serde_json::from_str(&l).expect("JSON");
        let p = &m["params"];
        let result = match m["method"].as_str().unwrap_or_default() {
            "initialize" => json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true,
                "sessionCapabilities": {"resume": {}, "fork": {}, "list": {}}}}),
            // In two pages; one is of a folder in no project.
            "session/list" if p["cursor"].is_null() => json!({"nextCursor": "2", "sessions": [
                {"sessionId": "ses_8", "cwd": std::env::temp_dir(), "title": "Elsewhere"},
                {"sessionId": "../ses", "cwd": std::env::temp_dir()}]}),
            "session/list" => json!({"sessions": [{"sessionId": "ses_7",
                "cwd": std::env::current_dir().expect("cwd"),
                "title": "Fix the list", "updatedAt": "2026-12-24T10:00:00Z"}]}),
            "session/new" => json!({"sessionId": "ses_1"}),
            "session/fork" => json!({"sessionId": "ses_2"}),
            "session/load" => {
                text(&p["sessionId"], "as I said before");
                json!({})
            }
            "session/resume" => json!({}),
            "session/prompt" => {
                let said = p["prompt"][0]["text"].as_str().unwrap_or_default();
                json!({"stopReason": turn(said, &p["sessionId"], &mut lines)})
            }
            _ => continue,
        };
        write(&json!({"jsonrpc": "2.0", "id": m["id"], "result": result}));
    }
    std::process::exit(0);
}

type Lines = std::io::Lines<std::io::StdinLock<'static>>;

/// `write FILE WORDS`, `ask`, `wait`, or a merge it is told to settle.
fn turn(said: &str, session: &Value, lines: &mut Lines) -> &'static str {
    let mut w = said.splitn(3, ' ');
    match (w.next(), w.next(), w.next()) {
        (Some("write"), Some(file), Some(words)) => {
            let words = words.lines().next().unwrap_or_default();
            std::fs::write(file, format!("one\n{words}\nthree\n")).expect("write");
            text(session, &format!("wrote {file}"));
        }
        (Some("ask"), ..) => {
            write(
                &json!({"jsonrpc": "2.0", "id": 9, "method": "session/request_permission",
                "params": {"sessionId": session,
                    "toolCall": {"toolCallId": "t", "title": "Run the tests", "kind": "execute"},
                    "options": [{"optionId": "y", "name": "Allow", "kind": "allow_once"}]}}),
            );
            let l = lines.next().expect("answer").expect("line");
            text(session, &l);
        }
        (Some("wait"), ..) => {
            text(session, "waiting");
            while let Some(Ok(l)) = lines.next() {
                if l.contains("session/cancel") {
                    return "cancelled";
                }
            }
        }
        _ if said.contains("merge") => {
            let here = Path::new(".");
            let _ = std::process::Command::new("git")
                .args(["merge", "main"])
                .stdin(std::process::Stdio::null())
                .output();
            std::fs::write("list.txt", "one\nboth\nthree\n").expect("write");
            git(here, &["commit", "-qam", "both"]);
            text(session, "settled it");
        }
        _ => text(session, &format!("you said {said}")),
    }
    "end_turn"
}

fn git(dir: &Path, args: &[&str]) {
    let o = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("git");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "git {args:?}: {err}");
}

/// What an agent had before is listed by the agent, and goes on in the app.
#[tokio::test(flavor = "multi_thread")]
async fn a_past_conversation_of_any_agent_goes_on_in_the_app() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path()).await;
    let at = format!("/projects/{}/chats/past", api.id);
    let (code, v) = api.send(&format!("{at}?agent=opencode"), None).await;
    assert_eq!(code, 200, "{v}");
    let ids: Vec<_> = v
        .as_array()
        .expect("list")
        .iter()
        .map(|x| &x["id"])
        .collect();
    assert_eq!(ids, ["ses_8", "ses_7"], "{v}");
    let on = |n: usize| {
        let x = &v[n];
        json!({"agent": "opencode", "session": x["id"], "folder": x["folder"], "title": x["title"]})
    };
    let (code, no) = api.send(&at, Some(on(0))).await;
    assert_eq!(code, 400, "its folder is in no project: {no}");
    let (code, c) = api.send(&at, Some(on(1))).await;
    assert_eq!(code, 200, "{c}");
    assert_eq!(
        (&c["title"], &c["session"]),
        (&json!("Fix the list"), &json!("ses_7"))
    );
    let (_, again) = api.send(&at, Some(on(1))).await;
    assert_eq!(again["id"], c["id"], "one conversation is open once");
    assert_eq!(api.send(&format!("{at}?agent=aider"), None).await.0, 400);
}

struct Api {
    base: String,
    token: String,
    id: String,
    _serve: tokio::process::Child,
}

impl Api {
    /// `director serve` over a home and a repository in `tmp`, made when
    /// they are not there yet.
    async fn start(tmp: &Path) -> Self {
        let (home, repo, bin) = (tmp.join("home"), tmp.join("app"), tmp.join("bin"));
        if !repo.exists() {
            for d in [&home, &repo, &bin] {
                std::fs::create_dir_all(d).expect("mkdir");
            }
            let me = std::env::current_exe().expect("exe");
            let name = format!("opencode{}", std::env::consts::EXE_SUFFIX);
            std::fs::copy(me, bin.join(name)).expect("copy");
            std::fs::write(repo.join("list.txt"), "one\ntwo\nthree\n").expect("write");
            git(&repo, &["init", "-q", "-b", "main"]);
            for (k, v) in [
                ("user.name", "t"),
                ("user.email", "t@example.invalid"),
                ("commit.gpgsign", "false"),
                ("core.autocrlf", "false"),
            ] {
                git(&repo, &["config", k, v]);
            }
            git(&repo, &["add", "-A"]);
            git(&repo, &["commit", "-qm", "first"]);
        }
        let info = home.join("server").join("server.json");
        let _ = std::fs::remove_file(&info);
        let mut path = vec![bin];
        path.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let serve = tokio::process::Command::new(
            std::env::var_os("DIRECTOR_TEST_BIN")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into()),
        )
        .args(["serve", "--port", "0"])
        .env("DIRECTOR_HOME", &home)
        .env("PATH", std::env::join_paths(path).expect("path"))
        .env("CLAUDE_CONFIG_DIR", tmp.join("claude"))
        .env("CODEX_HOME", tmp.join("codex"))
        .env("GEMINI_CLI_HOME", tmp.join("gemini"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("serve");
        let mut port = None;
        for _ in 0..150 {
            port = std::fs::read(&info)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .and_then(|v| v["port"].as_u64());
            if port.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let mut api = Self {
            base: format!("http://127.0.0.1:{}/api/v1", port.expect("it serves")),
            token: std::fs::read_to_string(home.join("server").join("token")).expect("token"),
            id: String::new(),
            _serve: serve,
        };
        let p = api.post("/projects", json!({"repo": repo})).await;
        api.id = p["id"].as_str().expect("id").to_owned();
        api
    }

    async fn send(&self, path: &str, body: Option<Value>) -> (u16, Value) {
        let url = format!("{}{path}", self.base);
        let c = reqwest::Client::new();
        let r = match body {
            Some(b) => c.post(url).json(&b),
            None => c.get(url),
        };
        let r = r.bearer_auth(&self.token).send().await.expect("send");
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    async fn get(&self, path: &str) -> Value {
        let (code, v) = self.send(path, None).await;
        assert_eq!(code, 200, "{path}: {v}");
        v
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let (code, v) = self.send(path, Some(body)).await;
        assert!((200..300).contains(&code), "{path}: {v}");
        v
    }

    fn at(&self, rest: &str) -> String {
        format!("/projects/{}{rest}", self.id)
    }

    async fn open(&self, body: Value) -> Value {
        self.post(&self.at("/chats"), body).await
    }

    async fn act(&self, chat: &Value, body: Value) -> Value {
        let c = chat["id"].as_str().expect("id");
        self.post(&self.at(&format!("/chats/{c}")), body).await
    }

    async fn refused(&self, chat: &Value, body: Value) -> String {
        let c = chat["id"].as_str().expect("id");
        let (code, v) = self
            .send(&self.at(&format!("/chats/{c}")), Some(body))
            .await;
        assert_eq!(code, 400, "{v}");
        v["error"].as_str().unwrap_or_default().to_owned()
    }

    /// Looks at a chat until `is` says so; how it stands then, with all that
    /// was said.
    async fn until(&self, chat: &Value, what: &str, is: impl Fn(&Value) -> bool) -> Value {
        use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
        let c = chat["id"].as_str().expect("id");
        let url = format!(
            "{}{}",
            self.base.replacen("http", "ws", 1),
            self.at(&format!("/chats/{c}/attach?since=0"))
        );
        let mut req = url.into_client_request().expect("request");
        req.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            format!("director.v1, director-token.{}", self.token)
                .parse()
                .expect("header"),
        );
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("attach");
        let mut all = std::collections::BTreeMap::new();
        let mut last = Value::Null;
        let seen = tokio::time::timeout(Duration::from_secs(40), async {
            loop {
                match ws.next().await {
                    Some(Ok(Message::Text(t))) => {
                        let mut v: Value = serde_json::from_str(&t).expect("JSON");
                        // Only what is new comes: put it with the rest.
                        for e in v["entries"].as_array().expect("entries") {
                            all.insert(e["n"].as_u64().expect("n"), e.clone());
                        }
                        v["entries"] = all.values().cloned().collect();
                        last = v;
                        if is(&last) {
                            return;
                        }
                    }
                    Some(Ok(_)) => {}
                    e => panic!("{what}: {e:?} after {last}"),
                }
            }
        })
        .await;
        assert!(seen.is_ok(), "{what}: {last}");
        last
    }

    async fn says(&self, chat: &Value, words: &str) -> Value {
        let is = |v: &Value| v["status"] == "idle" && v["entries"].to_string().contains(words);
        self.until(chat, words, is).await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_is_talked_to_and_is_there_again_after_a_restart() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path()).await;
    let l = api.get("/terminals/launchers").await;
    let agents = l["agents"].as_array().expect("agents");
    let of = |id: &str| agents.iter().find(|a| a["id"] == id).expect("agent");
    assert_eq!(of("opencode")["chat"]["ready"], true);
    let more = of("claude")["chat"]["install"].as_str().expect("install");
    assert!(more.starts_with("npm install -g @agentclientprotocol/"));
    assert!(of("aider")["chat"].is_null());

    let c = api
        .open(json!({"agent": "opencode", "prompt": "hello"}))
        .await;
    api.says(&c, "you said hello").await;
    let (code, _) = api
        .send(&api.at("/chats"), Some(json!({"agent": "aider"})))
        .await;
    assert_eq!(code, 400);

    let chat = c["id"].as_str().expect("id");

    // What it asks is in the inbox and on the page of all agents.
    api.act(&c, json!({"act": "say", "text": "ask"})).await;
    let v = api.until(&c, "asks", |v| v["asks"][0]["id"].is_u64()).await;
    let inbox = api.get("/inbox").await;
    let e = &inbox["entries"][0];
    assert_eq!(
        (&e["source"], &e["kind"]),
        (&json!("chat"), &json!("needs_you"))
    );
    assert_eq!(e["detail"], "Run the tests");
    let now = api.get("/agents/now").await;
    assert_eq!(
        (&now[0]["kind"], &now[0]["state"]),
        (&json!("chat"), &json!("needs_you"))
    );
    let reply = json!({"act": "reply", "ask": v["asks"][0]["id"], "reply": {"pick": "y"}});
    api.act(&c, reply).await;
    api.says(&c, "selected").await;

    // What cannot go along is refused.
    let say = |x: Value| {
        let mut v = json!({"act": "say", "text": "look"});
        for (k, y) in x.as_object().expect("object") {
            v[k] = y.clone();
        }
        v
    };
    for f in ["../home/server/token", "nothing.txt"] {
        let why = api.refused(&c, say(json!({"files": [f]}))).await;
        assert!(why.contains("not in its folder"), "{why}");
    }
    let picture = json!({"images": [{"mime": "image/png", "data": "AAAA"}]});
    let why = api.refused(&c, say(picture)).await;
    assert!(why.contains("takes no pictures"), "{why}");
    api.act(&c, say(json!({"files": ["list.txt"]}))).await;
    api.says(&c, "you said look").await;

    let named = api.at(&format!("/chats/{chat}/files?q=list"));
    assert_eq!(api.get(&named).await, json!(["list.txt"]));

    // What another agent talks through: its line waits for the user's Enter.
    let b = json!({"agent": "claude", "cols": 120, "rows": 24});
    let t = api.post(&api.at("/chats/install"), b).await;
    assert_eq!(t["kind"], "shell", "{t}");
    let close = format!("/terminals/{}/close", t["id"].as_str().expect("id"));
    api.post(&api.at(&close), json!({})).await;

    // Another goes on with what was said here.
    let h = api.get(&api.at(&format!("/handoff?chat={chat}"))).await;
    assert_eq!(h["from"], "OpenCode");
    assert!(
        h["text"]
            .as_str()
            .is_some_and(|t| t.contains("you said hello"))
    );

    let f = api.act(&c, json!({"act": "fork"})).await;
    assert_ne!(f["id"], c["id"]);
    api.act(&f, json!({"act": "say", "text": "elsewhere"}))
        .await;
    let v = api.says(&f, "you said elsewhere").await;
    assert_eq!(v["session"], "ses_2");
    assert!(v["entries"].to_string().contains("you said hello"));
    api.act(&f, json!({"act": "close"})).await;

    // Written down within a moment, also when Director ends without a word.
    tokio::time::sleep(Duration::from_secs(3)).await;
    drop(api);
    let api = Api::start(tmp.path()).await;
    let all = api.get(&api.at("/chats")).await;
    assert_eq!(all.as_array().map(Vec::len), Some(1), "{all}");
    assert_eq!(
        (&all[0]["id"], &all[0]["status"]),
        (&c["id"], &json!("asleep"))
    );
    api.act(&c, json!({"act": "say", "text": "still there"}))
        .await;
    let v = api.says(&c, "you said still there").await;
    let said = v["entries"].to_string();
    assert!(said.contains("you said hello") && !said.contains("as I said before"));

    // It goes on in its own interface, and back in the app.
    let path = api.at(&format!("/chats/{chat}/terminal"));
    let t = api.post(&path, json!({"cols": 80, "rows": 24})).await;
    assert_eq!(
        (&t["agent"], &t["session"]),
        (&json!("opencode"), &json!("ses_1"))
    );
    assert_eq!(api.get(&api.at("/chats")).await, json!([]));
    let file = tmp
        .path()
        .join("home/server/chats")
        .join(format!("{chat}.json"));
    assert!(!file.exists());
    let id = t["id"].as_str().expect("id");
    let c = api
        .post(&api.at(&format!("/terminals/{id}/chat")), json!({}))
        .await;
    let v = api.says(&c, "as I said before").await;
    assert_eq!(v["session"], "ses_1");
    assert_eq!(api.get(&api.at("/terminals")).await, json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn chats_side_by_side_settle_what_collides() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path()).await;
    let new = |p: &str| json!({"agent": "opencode", "new_workspace": true, "prompt": p});
    let a = api.open(new("write list.txt by-a")).await;
    assert_eq!(a["place"], "opencode-1", "{a}");
    api.says(&a, "wrote list.txt").await;
    let b = api.open(new("write list.txt by-b")).await;
    assert_eq!(b["place"], "opencode-2", "{b}");
    api.says(&b, "wrote list.txt").await;

    let lanes = api.at("/lanes");
    for name in ["opencode-1", "opencode-2"] {
        api.post(&format!("{lanes}/{name}/land"), json!({})).await;
        let mut step = Value::Null;
        for _ in 0..300 {
            step = api.get(&lanes).await["landings"][name].clone();
            if !matches!(step["phase"].as_str(), Some("landing" | "asked")) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert_eq!(step["phase"], "landed", "{name}: {step}");
    }
    let list = std::fs::read_to_string(tmp.path().join("app/list.txt")).expect("read");
    assert_eq!(list.replace('\r', ""), "one\nboth\nthree\n");
    api.says(&b, "settled it").await;

    // A workspace stays while its chat works, and takes the chat along.
    let gone = format!("{lanes}/opencode-1/remove");
    api.act(&a, json!({"act": "say", "text": "wait"})).await;
    api.until(&a, "works", |v| v["status"] == "working").await;
    let (code, v) = api.send(&gone, Some(json!({"force": true}))).await;
    assert_eq!(code, 409, "{v}");
    api.act(&a, json!({"act": "stop"})).await;
    api.says(&a, "Stopped").await;
    api.post(&gone, json!({"force": true})).await;
    let all = api.get(&api.at("/chats")).await;
    assert_eq!(all.as_array().map(Vec::len), Some(1), "{all}");
    assert_eq!(all[0]["id"], b["id"]);
}
