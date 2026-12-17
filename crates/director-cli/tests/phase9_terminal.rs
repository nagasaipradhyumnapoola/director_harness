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
        let r = reqwest::Client::new()
            .post(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .expect("post");
        let ok = r.status().is_success();
        let v: Value = r.json().await.expect("json");
        assert!(ok, "{path}: {v}");
        v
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
