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
        assert!(out.contains("args=[]"), "{out:?}");
    } else {
        assert!(out.contains("args=[") && out.contains(evil), "{out:?}");
    }
    assert!(!out.contains("got=["), "{out:?}");
    assert!(!trace.exists(), "the prompt ran as a command");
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
