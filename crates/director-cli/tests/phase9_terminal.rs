//! Agents in terminals through `director serve` (O-A01, O-C01): a stand-in
//! for an agent's own interface is started with its first prompt.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

/// Prints its arguments, then each line it is given.
fn install(bin: &Path, name: &str) {
    if cfg!(windows) {
        std::fs::write(
            bin.join(format!("{name}.cmd")),
            "@echo off\r\necho args=[%*]\r\n:more\r\nset line=\r\nset /p line=ready:\r\n\
             echo got=[%line%]\r\ngoto more\r\n",
        )
        .expect("write");
    } else {
        let p = bin.join(name);
        std::fs::write(
            &p,
            "#!/bin/sh\nprintf 'args=['; printf '%s|' \"$@\"; echo ']'\n\
             printf 'ready:'; while read -r line; do echo \"got=[$line]\"; done\n",
        )
        .expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("mode");
        }
    }
}

/// An agent starts with the servers of its project, in one word that leaves
/// its prompt alone (ADR-070).
#[tokio::test]
async fn an_agent_starts_with_its_mcp_servers() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path()).await;
    let text = "claude mcp add --transport http docs https://docs.example/mcp";
    let v = api.post("/mcp/read", json!({"text": text})).await;
    assert_eq!(v[0]["name"], "docs", "{v}");
    api.post("/mcp", json!({"text": text})).await;
    let (_, v) = api.send("/mcp", None).await;
    assert_eq!(v["servers"][0]["state"], "ready", "{v}");
    assert_eq!(v["projects"][0]["id"], json!(api.project), "{v}");

    let seen = api.run("claude", "hello there", "ready:").await;
    let seen = seen.replace(['\r', '\n'], "");
    let at = seen.find("--mcp-config=").expect("it has them");
    let file = &seen[at + "--mcp-config=".len()..];
    let end = file.find(".json").expect("a file") + ".json".len();
    let text = std::fs::read_to_string(&file[..end]).expect("the file");
    assert!(text.contains("https://docs.example/mcp"), "{text}");

    // Not for this project: nothing is given.
    let who = json!({"not_in": [api.project]});
    api.post("/mcp/servers/docs/who", who).await;
    let seen = api.run("claude", "hello there", "ready:").await;
    assert!(!seen.contains("--mcp-config"), "{seen}");
}

struct Api {
    base: String,
    token: String,
    project: String,
    _serve: tokio::process::Child,
}

impl Api {
    async fn start(tmp: &Path) -> Self {
        let (home, repo, bin) = (tmp.join("home"), tmp.join("my app"), tmp.join("bin"));
        for d in [&home, &repo, &bin] {
            std::fs::create_dir_all(d).expect("mkdir");
        }
        // One takes its prompt as an argument, the other only typed.
        install(&bin, "claude");
        install(&bin, "aider");
        // Never one of the user's own.
        install(&bin, "codex");
        let mut path = vec![bin];
        path.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let serve = tokio::process::Command::new(
            // Set when the tests run on another machine than they were built on.
            std::env::var_os("DIRECTOR_TEST_BIN")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into()),
        )
        .args(["serve", "--port", "0"])
        .env("DIRECTOR_HOME", &home)
        .env("PATH", std::env::join_paths(path).expect("path"))
        // Never the user's own settings and conversations.
        .env("CLAUDE_CONFIG_DIR", tmp.join("claude"))
        .env("CODEX_HOME", tmp.join("codex"))
        .env("GEMINI_CLI_HOME", tmp.join("gemini"))
        // What only Director's checks may see.
        .env("DIRECTOR_SECRET_PROBE_9F2", "leak-9f2-value")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("serve");
        let info = home.join("server").join("server.json");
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
            project: String::new(),
            _serve: serve,
        };
        let p = api.post("/projects", json!({"repo": repo})).await;
        api.project = p["id"].as_str().expect("id").to_owned();
        api
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let (code, v) = self.send(path, Some(body)).await;
        assert!((200..300).contains(&code), "{path}: {v}");
        v
    }

    /// A GET without a body, a POST with one; the status and the answer.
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

    /// What a terminal that was just opened shows once `done`.
    async fn shows(&self, t: &Value, done: &str) -> String {
        let path = format!("/projects/{}/terminals", self.project);
        let id = t["id"].as_str().expect("id");
        let url = format!(
            "{}{path}/{id}/attach?after=0",
            self.base.replacen("http", "ws", 1)
        );
        read(&url, &self.token, done).await
    }

    /// Starts an agent and returns what its terminal shows once `done`.
    async fn run(&self, agent: &str, prompt: &str, done: &str) -> String {
        let path = format!("/projects/{}/terminals", self.project);
        let t = self
            .post(
                &path,
                json!({"agent": agent, "prompt": prompt, "cols": 200, "rows": 30}),
            )
            .await;
        assert_eq!(t["kind"], "agent", "{t}");
        let id = t["id"].as_str().expect("id");
        let url = format!(
            "{}{path}/{id}/attach?after=0",
            self.base.replacen("http", "ws", 1)
        );
        let seen = read(&url, &self.token, done).await;
        self.post(&format!("{path}/{id}/close"), json!({})).await;
        seen
    }
}

/// The arguments a stand-in was started with.
fn started(out: &str) -> &str {
    let from = out.find("args=[").expect("its arguments");
    // One of them may have brackets of its own.
    let rest = out[from..].split("ready:").next().unwrap_or_default();
    &rest[..rest.rfind(']').expect("their end")]
}

/// `director` as an agent's hook runs it.
async fn hook(tmp: &Path, terminal: &str, args: &[&str], said: &Value) -> String {
    use tokio::io::AsyncWriteExt;
    let bin = std::env::var_os("DIRECTOR_TEST_BIN")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into());
    let mut c = tokio::process::Command::new(bin)
        .arg("agent-said")
        .args(args)
        .env("DIRECTOR_HOME", tmp.join("home"))
        .env("DIRECTOR_TERMINAL", terminal)
        .env_remove("CLAUDE_CONFIG_DIR")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("hook");
    let mut to = c.stdin.take().expect("stdin");
    to.write_all(said.to_string().as_bytes())
        .await
        .expect("write");
    drop(to);
    let out = c.wait_with_output().await.expect("hook");
    assert!(out.status.success(), "a hook never fails");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

async fn read(url: &str, token: &str, done: &str) -> String {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
    let mut req = url.into_client_request().expect("request");
    req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        format!("director.v1, director-token.{token}")
            .parse()
            .expect("header"),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("attach");
    let mut out = String::new();
    let r = tokio::time::timeout(Duration::from_secs(40), async {
        while !out.contains(done) {
            match ws.next().await {
                Some(Ok(Message::Binary(b))) => out.push_str(&String::from_utf8_lossy(&b)),
                Some(Ok(_)) => {}
                e => panic!("{e:?} after {out:?}"),
            }
        }
        // A little longer, for what should not come.
        while let Ok(Some(Ok(m))) = tokio::time::timeout(Duration::from_secs(1), ws.next()).await {
            if let Message::Binary(b) = m {
                out.push_str(&String::from_utf8_lossy(&b));
            }
        }
    })
    .await;
    assert!(r.is_ok(), "never saw {done:?} in {out:?}");
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_get_their_first_prompt_and_nothing_is_sent_for_the_user() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path()).await;
    let trace: PathBuf = tmp.path().join("my app").join("ran.txt");

    // Typed, whole, on its input line: the agent has not been given it yet.
    let out = api.run("aider", "fix the\nparser", "fix the parser").await;
    assert!(!out.contains("got=[fix"), "{out:?}");

    // What looks like a second command stays text, however it is passed.
    let evil = "a & echo x> ran.txt";
    let out = api.run("claude", evil, "ran.txt").await;
    if cfg!(windows) {
        // A batch file's arguments are read by cmd.exe, so it is typed.
        let args = started(&out);
        assert!(!args.contains("ran.txt"), "{out:?}");
    } else {
        assert!(out.contains("args=[") && out.contains(evil), "{out:?}");
    }
    assert!(!out.contains("got=["), "{out:?}");
    assert!(!trace.exists(), "the prompt ran as a command");
}

/// A model and a mode go to the agent's own flags: as chosen for this
/// start, else as chosen for the agent.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_starts_the_way_the_user_chose() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path()).await;
    let at = format!("/projects/{}/terminals", api.project);
    let open = async |more: Value| {
        let mut b = json!({"agent": "claude", "cols": 200, "rows": 30});
        for (k, v) in more.as_object().expect("fields") {
            b[k] = v.clone();
        }
        let t = api.post(&at, b).await;
        api.shows(&t, "ready:").await
    };
    let usual = |out: &str| !out.contains("--model") && !out.contains("permission");
    let out = open(json!({})).await;
    assert!(usual(&out), "{out:?}");

    let set = json!({"model": "opus", "permissions": "edits"});
    let can = api.post("/agents/claude/settings", set).await;
    assert_eq!(can["now"]["model"], "opus", "{can}");
    let out = open(json!({})).await;
    assert!(
        out.contains("--model") && out.contains("opus") && out.contains("acceptEdits"),
        "{out:?}"
    );
    let out = open(json!({"model": "sonnet", "permissions": "full"})).await;
    assert!(
        out.contains("sonnet") && out.contains("--dangerously-skip-permissions"),
        "{out:?}"
    );
    assert!(!out.contains("acceptEdits"), "{out:?}");
    let out = open(json!({"model": "", "permissions": "ask"})).await;
    assert!(usual(&out), "{out:?}");

    // Neither a flag nor a command, and nothing an agent cannot be told.
    for bad in [
        json!({"agent": "claude", "model": "--resume"}),
        json!({"agent": "claude", "model": "x&calc"}),
        json!({"agent": "aider", "permissions": "edits"}),
    ] {
        let mut b = bad.clone();
        (b["cols"], b["rows"]) = (json!(80), json!(24));
        assert_eq!(api.send(&at, Some(b)).await.0, 400, "{bad}");
    }
    let no = json!({"account": "nobody"});
    assert_eq!(api.send("/agents/claude/settings", Some(no)).await.0, 400);
    let l = api.send("/terminals/launchers", None).await.1;
    let claude = l["agents"]
        .as_array()
        .and_then(|a| a.iter().find(|a| a["id"] == "claude"))
        .expect("claude");
    assert_eq!(claude["can"]["now"]["model"], "opus", "{claude}");
}

/// Claude Code is started with hooks that call Director, so what it does is
/// known and not guessed, and so are its account's limits.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_says_itself_how_it_does() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path()).await;
    let at = format!("/projects/{}/terminals", api.project);
    let b = json!({"agent": "claude", "cols": 200, "rows": 30});
    let t = api.post(&at, b.clone()).await;
    let out = api.shows(&t, "ready:").await;
    assert!(started(&out).contains("--settings"), "{out:?}");
    let bin = tmp.path().join("home").join("said-bin");
    let read = |name: &str| -> Value {
        serde_json::from_slice(&std::fs::read(bin.join(name)).expect(name)).expect("json")
    };
    let set = read("claude-line.json");
    assert_eq!(
        set["hooks"]["Stop"][0]["hooks"][0]["command"],
        "director-said"
    );
    assert_eq!(set["hooks"]["Stop"][0]["hooks"][0]["async"], true);
    assert_eq!(set["statusLine"]["command"], "director-said --line");

    // What the hooks call is on its PATH.
    let id = t["id"].as_str().expect("id").to_owned();
    let now = async || {
        let all = api.send(&at, None).await.1;
        let mut all = all.as_array().expect("list").clone();
        all.retain(|x| x["id"] == id.as_str());
        all.remove(0)
    };
    let dir = tmp.path();
    let said = async |v: Value| hook(dir, &id, &[], &v).await;
    said(json!({"hook_event_name": "UserPromptSubmit", "session_id": "s-1"})).await;
    let x = now().await;
    assert_eq!(
        (&x["stage"], &x["session"]),
        (&json!("working"), &json!("s-1")),
        "{x}"
    );
    said(
        json!({"hook_event_name": "Notification", "session_id": "s-1",
        "notification_type": "permission_prompt", "message": "May I run it?"}),
    )
    .await;
    assert_eq!(now().await["attention"]["text"], "May I run it?");
    said(json!({"hook_event_name": "Stop", "session_id": "s-1"})).await;
    let x = now().await;
    assert_eq!(x["stage"], "done", "{x}");
    assert!(x["attention"].is_null(), "{x}");
    let cards = api.send("/agents/now", None).await.1;
    assert_eq!(cards[0]["state"], "done", "{cards}");

    // Nonsense, and a terminal that is gone, are no trouble to the agent.
    hook(dir, "00", &[], &json!({"hook_event_name": "Stop"})).await;
    hook(dir, &id, &[], &json!("what?")).await;

    // Its status line is told the account's limits.
    let v = json!({"model": {"display_name": "Opus"},
        "rate_limits": {"five_hour": {"used_percentage": 91.0, "resets_at": 4_000_000_000_u64}}});
    let line = hook(dir, &id, &["--line"], &v).await;
    assert!(line.contains("Opus") && line.contains("91%"), "{line}");
    let u = api.send("/usage", None).await.1;
    assert_eq!(u["limits"][0]["agent"], "claude", "{u}");
    assert_eq!(u["limits"][0]["windows"][0]["used_percent"], 91.0, "{u}");

    // A status line of the user's own stays.
    let own = tmp.path().join("claude");
    std::fs::create_dir_all(&own).expect("mkdir");
    std::fs::write(
        own.join("settings.json"),
        r#"{"statusLine":{"type":"command","command":"mine"}}"#,
    )
    .expect("write");
    let t = api.post(&at, b).await;
    let out = api.shows(&t, "ready:").await;
    assert!(!started(&out).contains("claude-line.json"), "{out:?}");
    assert!(read("claude.json")["statusLine"].is_null());
}

/// An agent that waits is put to sleep and goes on with the same
/// conversation in the same terminal, also after Director was gone.
#[tokio::test(flavor = "multi_thread")]
async fn an_idle_agent_sleeps_and_goes_on_with_its_session() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path()).await;
    let at = format!("/projects/{}/terminals", api.project);
    let size = json!({"cols": 200, "rows": 30});
    let b = json!({"agent": "claude", "model": "opus", "permissions": "edits", "cols": 200, "rows": 30});
    let t = api.post(&at, b).await;
    api.shows(&t, "ready:").await;
    let id = t["id"].as_str().expect("id").to_owned();
    let own = format!("{at}/{id}");
    let sleep = format!("{own}/sleep");
    let (code, v) = api.send(&sleep, Some(json!({}))).await;
    assert_eq!(code, 400, "its conversation is not known yet: {v}");
    let said = json!({"hook_event_name": "Stop", "session_id": "s-1"});
    hook(tmp.path(), &id, &[], &said).await;
    let v = api.post(&sleep, json!({})).await;
    assert_eq!(
        (&v["asleep"], &v["running"]),
        (&json!(true), &json!(false)),
        "{v}"
    );

    // It did not end: nobody has to look at it.
    let cards = api.send("/agents/now", None).await.1;
    assert_eq!(cards[0]["state"], "idle", "{cards}");
    let inbox = api.send("/inbox", None).await.1;
    assert!(!inbox.to_string().contains(&id), "{inbox}");

    let goes_on = |out: &str| {
        let args = started(out).to_owned();
        for want in ["--resume", "s-1", "opus", "acceptEdits"] {
            assert!(args.contains(want), "{want}: {args}");
        }
    };
    let v = api.post(&format!("{own}/wake"), size.clone()).await;
    assert_eq!((&v["id"], &v["woken"]), (&t["id"], &json!(1)), "{v}");
    assert_eq!(v["started_at"], t["started_at"]);
    goes_on(&api.shows(&t, "ready:").await);
    let (code, _) = api.send(&format!("{own}/wake"), Some(size.clone())).await;
    assert_eq!(code, 400, "it is awake");

    for bad in [1, 100_000] {
        let b = json!({"after_minutes": bad});
        assert_eq!(api.send("/agents/sleep", Some(b)).await.0, 400);
    }
    api.post("/agents/sleep", json!({"after_minutes": 30}))
        .await;

    // Director stops without a word, and is started again.
    drop(api);
    std::fs::remove_file(tmp.path().join("home").join("server").join("server.json")).expect("rm");
    let api = Api::start(tmp.path()).await;
    let when = api.send("/agents/sleep", None).await.1;
    assert_eq!(when["after_minutes"], 30, "{when}");
    let all = api.send(&at, None).await.1;
    assert_eq!(
        (&all[0]["id"], &all[0]["asleep"]),
        (&t["id"], &json!(true)),
        "{all}"
    );
    api.post(&format!("{own}/wake"), size).await;
    goes_on(&api.shows(&t, "ready:").await);
    api.post(&format!("{own}/close"), json!({})).await;
}

/// An agent takes on what was chosen for it since, in the same conversation,
/// and one that ended by itself can go on too.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_starts_again_with_what_was_changed() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path()).await;
    let at = format!("/projects/{}/terminals", api.project);
    let size = json!({"cols": 200, "rows": 30});
    let b = json!({"agent": "claude", "model": "haiku", "cols": 200, "rows": 30});
    let t = api.post(&at, b).await;
    api.shows(&t, "ready:").await;
    let id = t["id"].as_str().expect("id").to_owned();
    let restart = format!("{at}/{id}/restart");
    let news = async || {
        let all = api.send(&at, None).await.1;
        all[0]["news"].clone()
    };
    let (code, v) = api.send(&restart, Some(size.clone())).await;
    assert_eq!(code, 400, "its conversation is not known yet: {v}");
    let said = json!({"hook_event_name": "Stop", "session_id": "s-1"});
    hook(tmp.path(), &id, &[], &said).await;
    assert!(news().await.is_null());

    let set = json!({"permissions": "full"});
    api.post("/agents/claude/settings", set).await;
    assert_eq!(news().await, true);
    let v = api.post(&restart, size.clone()).await;
    assert_eq!((&v["id"], &v["running"]), (&t["id"], &json!(true)), "{v}");
    let out = api.shows(&t, "ready:").await;
    for want in ["--resume", "s-1", "haiku", "--dangerously-skip-permissions"] {
        assert!(started(&out).contains(want), "{want}: {out:?}");
    }
    assert!(news().await.is_null());

    // Its program is ended from outside; Windows and Unix call that alike.
    let v = api.post(&format!("{at}/{id}/sleep"), json!({})).await;
    assert_eq!(v["asleep"], true, "{v}");
    api.post(&restart, size).await;
    assert!(started(&api.shows(&t, "ready:").await).contains("s-1"));
    let (code, _) = api
        .send(
            "/agents/claude/settings",
            Some(json!({"shared_server": true})),
        )
        .await;
    assert_eq!(code, 400, "it has no server to share");
}

/// Each Codex has its own server, where its program can be told so, until
/// the user wants them to share one.
#[tokio::test(flavor = "multi_thread")]
async fn a_codex_does_not_share_its_server_unasked() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path()).await;
    let starts = async || {
        let out = api.run("codex", "", "ready:").await;
        started(&out).to_owned()
    };
    assert!(!starts().await.contains("--no-daemon"), "an older one");
    // A newer one: the same, and it says so when asked.
    let bin = tmp.path().join("bin");
    let old = bin.join(if cfg!(windows) { "codex.cmd" } else { "codex" });
    let text = std::fs::read_to_string(&old).expect("read");
    let (first, rest) = text.split_once('\n').expect("lines");
    let help = if cfg!(windows) {
        "if \"%~1\"==\"--help\" (echo   --no-daemon & exit /b)\r"
    } else {
        "[ \"$1\" = --help ] && { echo '  --no-daemon'; exit; }"
    };
    std::fs::write(&old, format!("{first}\n{help}\n{rest}")).expect("write");
    let own = starts().await;
    assert!(own.contains("--no-daemon"), "{own}");
    api.post("/agents/codex/settings", json!({"shared_server": true}))
        .await;
    assert!(!starts().await.contains("--no-daemon"));
}

/// Every agent that has a way to tell is given it with its start, sleeps, and
/// is woken in the words it takes.
#[tokio::test(flavor = "multi_thread")]
async fn each_agent_tells_in_its_own_way_and_sleeps() {
    let tmp = tempfile::tempdir().expect("tmp");
    let home = tmp.path().join("home");
    let api = Api::start(tmp.path()).await;
    let at = format!("/projects/{}/terminals", api.project);
    let read = |p: PathBuf| std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p:?}: {e}"));
    let own = |f: &str| read(home.join("said-bin").join(f));
    for (agent, flag, on, goes_on) in [
        ("droid", "droid.json", "Stop", "--resume"),
        ("copilot", "--plugin-dir=", "Stop", "--resume=s-9"),
        ("pi", "--extension", "Stop", "--session"),
        ("qwen", "", "Stop", "--resume"),
        ("gemini", "", "AfterAgent", "--resume"),
    ] {
        install(&tmp.path().join("bin"), agent);
        let t = api
            .post(&at, json!({"agent": agent, "cols": 200, "rows": 30}))
            .await;
        let out = api.shows(&t, "ready:").await;
        assert!(started(&out).contains(flag), "{agent}: {out:?}");
        if flag.is_empty() {
            let mut all = std::fs::read_dir(home.join("mcp").join("given")).expect("given");
            let f = all.find_map(|f| {
                let f = f.expect("file").path();
                let name = f.file_name()?.to_str()?;
                name.starts_with(agent).then(|| read(f.clone()))
            });
            // Unless an administrator of this computer gave it one.
            let v: Value = serde_json::from_str(&f.expect("its defaults")).expect("json");
            assert_eq!(
                v["hooks"][on][0]["hooks"][0]["command"], "director-said",
                "{v}"
            );
        }
        let id = t["id"].as_str().expect("id").to_owned();
        let said = json!({"hook_event_name": on, "session_id": "s-9"});
        hook(tmp.path(), &id, &[], &said).await;
        let v = api.post(&format!("{at}/{id}/sleep"), json!({})).await;
        assert_eq!(v["asleep"], true, "{agent}: {v}");
        let size = json!({"cols": 200, "rows": 30});
        api.post(&format!("{at}/{id}/wake"), size).await;
        let out = api.shows(&t, "ready:").await;
        let args = started(&out);
        assert!(
            args.contains(goes_on) && args.contains("s-9"),
            "{agent}: {args}"
        );
        api.post(&format!("{at}/{id}/close"), json!({})).await;
    }
    assert!(own("copilot/plugin.json").contains("hooks.json"));
    assert!(own("copilot/hooks.json").contains("director-said"));
    assert!(own("droid.json").contains("director-said"));
    let pi = own("pi.js");
    assert!(
        !pi.contains("\"DIRECTOR\"") && pi.contains("agent-said"),
        "{pi}"
    );
}

/// A past conversation shows what its agent started, counts in the usage,
/// and goes on in a terminal where it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_past_conversation_is_opened_with_its_subagents_and_goes_on() {
    let tmp = tempfile::tempdir().expect("tmp");
    let repo = tmp.path().join("my app");
    let talks = tmp.path().join("claude").join("projects").join("p");
    let below = talks.join("s-1").join("subagents");
    std::fs::create_dir_all(&below).expect("mkdir");
    let day = |ago: i64| {
        (chrono::Utc::now() - chrono::Duration::days(ago))
            .format("%Y-%m-%dT00:00:01Z")
            .to_string()
    };
    let talk = |id: &str, cwd: &Path, text: &str, at: &str| {
        let user = json!({"type": "user", "sessionId": id, "cwd": cwd, "timestamp": at,
            "message": {"role": "user", "content": text}});
        let mut own = json!({"type": "assistant", "sessionId": id, "cwd": cwd, "timestamp": at,
            "message": {"id": format!("m-{text}"), "role": "assistant", "model": "claude-opus-5-6",
                "content": [{"type": "text", "text": "Yes."}],
                "usage": {"input_tokens": 1000, "output_tokens": 100}}});
        own["uuid"] = json!(text);
        format!("{user}\n{own}\n")
    };
    let put = |p: PathBuf, text: String| std::fs::write(p, text).expect("write");
    put(
        talks.join("s-1.jsonl"),
        talk("s-1", &repo, "Fix the parser", &day(0)),
    );
    put(
        below.join("agent-a7.jsonl"),
        talk("s-1", &repo, "Find every caller", &day(0)),
    );
    put(
        talks.join("s-2.jsonl"),
        talk("s-2", tmp.path(), "Elsewhere", &day(40)),
    );
    let api = Api::start(tmp.path()).await;

    let all = api.send("/sessions", None).await.1;
    assert_eq!(all.as_array().map(Vec::len), Some(2), "{all}");
    let s = api.send("/sessions/claude:s-1", None).await.1;
    let sub = &s["subagents"][0];
    assert_eq!(sub["reference"], "claude:s-1/agent-a7", "{s}");
    let one = api.send("/sessions/claude:s-1%2Fagent-a7", None).await.1;
    assert_eq!(one["session"]["summary"]["parent"], "s-1", "{one}");
    assert_eq!(one["continuation"]["kind"], "reconstructed", "{one}");
    let size = json!({"cols": 200, "rows": 30});
    let (code, _) = api
        .send("/sessions/claude:s-1%2Fagent-a7/open", Some(size.clone()))
        .await;
    assert_eq!(code, 400, "a subagent goes on only with its parent");

    // Two answers today; the one of long ago is asked for by itself.
    let u = api.send("/usage?days=7", None).await.1;
    assert_eq!(u["used"].as_array().map(Vec::len), Some(1), "{u}");
    assert_eq!(u["used"][0]["tokens"]["input"], 2000, "{u}");
    assert!(u["used"][0]["cost_usd"].is_null(), "no price is known: {u}");
    let price = json!({"model": "anthropic/claude-opus-5-6", "input_per_mtok": 5.0, "output_per_mtok": 25.0});
    std::fs::write(
        tmp.path().join("home").join("prices.json"),
        json!({"models": {"anthropic/claude-opus-5-6": price}}).to_string(),
    )
    .expect("write");
    let u = api.send("/usage?days=60", None).await.1;
    assert_eq!(u["used"].as_array().map(Vec::len), Some(2), "{u}");
    let today = u["used"][1]["cost_usd"].as_f64().expect("an estimate");
    assert!((today - 0.015).abs() < 1e-9, "{u}");

    let t = api.post("/sessions/claude:s-1/open", size.clone()).await;
    assert_eq!(
        (&t["session"], &t["agent"]),
        (&json!("s-1"), &json!("claude"))
    );
    let out = api.shows(&t, "ready:").await;
    let args = started(&out);
    assert!(
        args.contains("--resume") && args.contains("s-1") && args.contains("claude-opus-5-6"),
        "{out:?}"
    );
    // Its folder is in no project.
    let (code, v) = api.send("/sessions/claude:s-2/open", Some(size)).await;
    assert_eq!(code, 400, "{v}");
}

/// Whoever an agent starts gets a tile of its own, through what it takes
/// for tmux.
#[tokio::test(flavor = "multi_thread")]
async fn a_team_has_a_terminal_for_each() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path()).await;
    let at = format!("/projects/{}/terminals", api.project);
    let open = async |team: bool| {
        let b = json!({"agent": "claude", "team": team, "cols": 200, "rows": 30});
        api.post(&at, b).await
    };
    let alone = open(false).await;
    let lead = open(true).await;
    assert_eq!(lead["team"], true, "{lead}");
    let id = |t: &Value| t["id"].as_str().expect("id").to_owned();
    let tmux = async |of: &Value, args: &[&str]| {
        let path = format!("/terminals/{}/tmux", id(of));
        let (code, v) = api.send(&path, Some(json!({"args": args}))).await;
        (
            code,
            v["out"].as_str().unwrap_or_default().trim().to_owned(),
            v,
        )
    };
    // One that has no team can start none.
    assert_eq!(tmux(&alone, &["split-window"]).await.0, 400);

    let split = ["split-window", "-t", "x:0", "-h", "-P", "-F", "#{pane_id}"];
    let first = tmux(&lead, &split).await.1;
    let second = tmux(&lead, &split).await.1;
    assert!(
        first.starts_with('%') && first != second,
        "{first} {second}"
    );
    tmux(&lead, &["select-pane", "-t", &first, "-T", "tester"]).await;
    let all = api.send(&at, None).await.1;
    let its: Vec<&Value> = all
        .as_array()
        .expect("list")
        .iter()
        .filter(|t| t["lead"] == lead["id"])
        .collect();
    assert_eq!(its.len(), 2, "one for each: {all}");
    assert_eq!(its[0]["title"], "tester", "{all}");
    assert_eq!(its[0]["kind"], "agent", "{all}");

    // It types there, and there `tmux` is Director too.
    let ask = "tmux list-panes -F 'here=#{pane_title}.'";
    let sent = tmux(&lead, &["send-keys", "-t", &first, ask, "Enter"]).await;
    assert_eq!(sent.2["code"], 0, "{}", sent.2);
    let seen = api.shows(its[0], "here=Teammate 2.").await;
    assert!(seen.contains("here=tester."), "{seen:?}");
    let (_, text, _) = tmux(&lead, &["capture-pane", "-p", "-t", &first]).await;
    assert!(text.contains("here=tester."), "{text:?}");

    // Terminals of others are not there for it.
    let other = u64::from_str_radix(&id(&alone), 16).expect("hex");
    let (_, _, v) = tmux(&lead, &["send-keys", "-t", &format!("%{other}"), "x"]).await;
    assert_eq!(v["code"], 1, "{v}");
    assert_eq!(tmux(&lead, &["frobnicate"]).await.2["code"], 1);

    tmux(&lead, &["kill-pane", "-t", &second]).await;
    api.post(&format!("{at}/{}/close", id(&lead)), json!({}))
        .await;
    let left = api.send(&at, None).await.1;
    let left: Vec<_> = left.as_array().expect("list").iter().map(id).collect();
    assert_eq!(left, [id(&alone)], "the team ends with its lead");
}

/// `director` is there in every terminal, and a note finds its tile.
#[tokio::test(flavor = "multi_thread")]
async fn a_note_shows_with_the_terminal_it_was_left_in() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path()).await;
    let at = format!("/projects/{}", api.project);
    let q = json!({"name": "say", "command": "director note half way there"});
    api.post(&format!("{at}/commands"), q).await;
    let open = json!({"command": "say", "cols": 120, "rows": 30});
    let t = api.post(&format!("{at}/terminals"), open).await;
    let id = t["id"].as_str().expect("id");
    let mut v = Value::Null;
    for _ in 0..200 {
        v = api.send(&format!("{at}/lanes"), None).await.1;
        if v["notes"][id].is_object() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(v["notes"][id]["text"], "half way there", "{v}");
}

/// Only what needs no keychain: the tests leave the user's own alone.
#[tokio::test]
async fn secrets_are_listed_by_name_and_a_command_keeps_its_exit_code() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (state, repo) = (tmp.path().join("state"), tmp.path().join("app"));
    std::fs::create_dir(&repo).expect("mkdir");
    let director = |args: &[&str]| {
        let mut c = tokio::process::Command::new(
            std::env::var_os("DIRECTOR_TEST_BIN")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into()),
        );
        c.arg("secrets")
            .args(args)
            .current_dir(&repo)
            .env("DIRECTOR_HOME", tmp.path().join("home"))
            .stdin(std::process::Stdio::null());
        c
    };
    let at = state.to_str().expect("utf-8");
    let out = director(&["list", "--json", "--state-dir", at])
        .output()
        .await
        .expect("list");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "[]");

    // Refused before the keychain is asked for anything.
    let out = director(&["set", "DIRECTOR_HOME", "--state-dir", at])
        .output()
        .await
        .expect("set");
    let why = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        !out.status.success() && why.contains("own settings"),
        "{why}"
    );

    let exit: &[&str] = if cfg!(windows) {
        &["cmd", "/c", "exit 5"]
    } else {
        &["sh", "-c", "exit 5"]
    };
    let mut args = vec!["run", "--state-dir", at, "--"];
    args.extend(exit);
    let status = director(&args).status().await.expect("run");
    assert_eq!(status.code(), Some(5));

    // A name without a value stops the command, and says which.
    std::fs::write(state.join("secrets.json"), r#"[{"name":"GONE_9F2"}]"#).expect("write");
    let out = director(&args).output().await.expect("run");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("GONE_9F2"));
}

/// A recipe comes with the repository, so what it asks for is not what it
/// gets. The secret here has no value in the keychain: reaching for it is an
/// error, which shows when it happens.
#[tokio::test]
async fn a_recipe_gets_only_the_secrets_the_user_names() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (state, repo) = (tmp.path().join("state"), tmp.path().join("app"));
    std::fs::create_dir_all(repo.join(".director")).expect("mkdir");
    std::fs::create_dir_all(&state).expect("mkdir");
    std::fs::write(state.join("secrets.json"), r#"[{"name":"GONE_9F2"}]"#).expect("write");
    std::fs::write(
        repo.join(".director").join("environment.toml"),
        "secrets = [\"GONE_9F2\"]\nsetup = [\"echo ran> ran.txt\"]\n",
    )
    .expect("write");
    let setup = async |more: &[&str]| {
        let out = tokio::process::Command::new(
            std::env::var_os("DIRECTOR_TEST_BIN")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into()),
        )
        .args(["environment", "setup", "--state-dir"])
        .arg(&state)
        .args(more)
        .current_dir(&repo)
        .env("DIRECTOR_HOME", tmp.path().join("home"))
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .expect("setup");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let ran = repo.join("ran.txt");

    // Named by the user: it is looked up, and said before anything runs. What
    // the error says depends on whether the machine has a keychain.
    let (ok, out, err) = setup(&["--yes", "--secret", "GONE_9F2"]).await;
    assert!(!ok && err.contains("the secret GONE_9F2"), "{out} {err}");
    assert!(out.contains("GONE_9F2=(your secret)"), "{out}");
    assert!(!ran.exists());

    // Asked for by the recipe only: not even looked up, and the user is told.
    let (ok, out, err) = setup(&["--yes"]).await;
    assert!(ok, "{out} {err}");
    assert!(out.contains("asks for the secret GONE_9F2"), "{out}");
    assert!(ran.exists());

    // A machine that is not known gets nothing, whatever is named.
    let (ok, _, err) = setup(&["--yes", "--secret", "GONE_9F2", "--host", "box"]).await;
    assert!(!ok && !err.contains("GONE_9F2"), "{err}");
}

/// The app's Environment view: the recipe is read, compared with this
/// computer and exported, and its setup runs in a terminal only as the user
/// saw it.
#[tokio::test(flavor = "multi_thread")]
async fn the_app_reads_checks_exports_and_sets_up_a_recipe() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path()).await;
    let repo = tmp.path().join("my app");
    let env = format!("/projects/{}/environment", api.project);

    let (code, v) = api.send(&env, None).await;
    assert_eq!((code, &v["exists"]), (200, &json!(false)), "{v}");
    let v = api.post(&format!("{env}/init"), json!({})).await;
    assert_eq!(v["wrote"], ".director/environment.toml", "{v}");
    let (code, v) = api.send(&format!("{env}/init"), Some(json!({}))).await;
    assert!(
        code >= 400 && v.to_string().contains("already there"),
        "{v}"
    );

    let (show, leak) = if cfg!(windows) {
        ("echo %GREETING%> ran.txt", "set > env.txt")
    } else {
        ("echo \"$GREETING\" > ran.txt", "env > env.txt")
    };
    let text = format!(
        "image = \"debian:12\"\nsetup = ['{show}', '{leak}']\n\n[tools]\nnosuchtool9f2 = \"*\"\n\n\
         [env]\nGREETING = \"hi\"\n"
    );
    std::fs::write(repo.join(".director").join("environment.toml"), &text).expect("write");
    let (_, v) = api.send(&env, None).await;
    assert_eq!(v["recipe"]["env"]["GREETING"], "hi", "{v}");
    let digest = v["digest"].as_str().expect("digest").to_owned();

    // What this computer lacks: a tool, which setup might install.
    let v = api.post(&format!("{env}/check"), json!({})).await;
    assert_eq!(v["fits"], false, "{v}");
    assert_eq!(v["lacks"][0]["what"], "nosuchtool9f2", "{v}");
    assert_eq!(v["lacks"][0]["fixable"], true, "{v}");
    let (code, _) = api
        .send(&format!("{env}/check"), Some(json!({"host": "--help"})))
        .await;
    assert_eq!(code, 400);

    let (_, v) = api.send(&format!("{env}/export/dockerfile"), None).await;
    assert!(
        v["text"].as_str().is_some_and(|t| t.contains("debian:12")),
        "{v}"
    );
    assert!(
        v["note"].as_str().is_some_and(|n| n.contains(".env")),
        "{v}"
    );
    let (code, _) = api.send(&format!("{env}/export/zip"), None).await;
    assert_eq!(code, 400);

    // Setup runs what the user was shown, or nothing.
    let terminals = format!("/projects/{}/terminals", api.project);
    let open = |digest: &str, secrets: Value| json!({"setup": {"digest": digest, "secrets": secrets}, "cols": 120, "rows": 30});
    let (code, _) = api
        .send(&terminals, Some(open(&digest, json!(["NONE_9F2"]))))
        .await;
    assert_eq!(code, 400, "a secret the project does not have");
    let (code, _) = api.send(&terminals, Some(open("abc", json!([])))).await;
    assert_eq!(code, 400);
    let other = "0".repeat(64);
    let t = api.post(&terminals, open(&other, json!([]))).await;
    assert_eq!(t["kind"], "setup", "{t}");
    let out = api.shows(&t, "look at it again").await;
    assert!(!out.contains("set up on"), "{out}");
    assert!(!repo.join("ran.txt").exists());

    let t = api.post(&terminals, open(&digest, json!([]))).await;
    api.shows(&t, "set up on this machine").await;
    let ran = std::fs::read_to_string(repo.join("ran.txt")).expect("ran");
    assert_eq!(ran.trim(), "hi");
    let seen = std::fs::read_to_string(repo.join("env.txt")).expect("env");
    assert!(seen.contains("GREETING=hi"), "{seen}");
    assert!(!seen.contains("leak-9f2-value"), "{seen}");
}
