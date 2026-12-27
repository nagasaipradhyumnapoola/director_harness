//! `director serve` with chats, for the tests of them.

// Each program uses its part of it.
#![allow(dead_code)]

use std::path::Path;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{Value, json};

pub fn git(dir: &Path, args: &[&str]) {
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

pub struct Api {
    base: String,
    token: String,
    pub id: String,
    _serve: tokio::process::Child,
}

impl Api {
    /// `director serve` over a home and a repository in `tmp`, made when
    /// they are not there yet. This program stands in for `agents`.
    pub async fn start(tmp: &Path, agents: &[&str]) -> Self {
        let (home, repo, bin) = (tmp.join("home"), tmp.join("app"), tmp.join("bin"));
        if !repo.exists() {
            for d in [&home, &repo, &bin] {
                std::fs::create_dir_all(d).expect("mkdir");
            }
            let me = std::env::current_exe().expect("exe");
            for a in agents {
                let to = bin.join(format!("{a}{}", std::env::consts::EXE_SUFFIX));
                std::fs::copy(&me, to).expect("copy");
            }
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

    pub fn base(&self) -> &str {
        &self.base
    }

    pub async fn send(&self, path: &str, body: Option<Value>) -> (u16, Value) {
        let url = format!("{}{path}", self.base);
        let c = reqwest::Client::new();
        let r = match body {
            Some(b) => c.post(url).json(&b),
            None => c.get(url),
        };
        let r = r.bearer_auth(&self.token).send().await.expect("send");
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    pub async fn get(&self, path: &str) -> Value {
        let (code, v) = self.send(path, None).await;
        assert_eq!(code, 200, "{path}: {v}");
        v
    }

    pub async fn post(&self, path: &str, body: Value) -> Value {
        let (code, v) = self.send(path, Some(body)).await;
        assert!((200..300).contains(&code), "{path}: {v}");
        v
    }

    pub fn at(&self, rest: &str) -> String {
        format!("/projects/{}{rest}", self.id)
    }

    pub async fn open(&self, body: Value) -> Value {
        self.post(&self.at("/chats"), body).await
    }

    pub async fn act(&self, chat: &Value, body: Value) -> Value {
        let c = chat["id"].as_str().expect("id");
        self.post(&self.at(&format!("/chats/{c}")), body).await
    }

    pub async fn refused(&self, chat: &Value, body: Value) -> String {
        let c = chat["id"].as_str().expect("id");
        let (code, v) = self
            .send(&self.at(&format!("/chats/{c}")), Some(body))
            .await;
        assert_eq!(code, 400, "{v}");
        v["error"].as_str().unwrap_or_default().to_owned()
    }

    /// Looks at a chat until `is` says so; how it stands then, with all that
    /// was said.
    pub async fn until(&self, chat: &Value, what: &str, is: impl Fn(&Value) -> bool) -> Value {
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

    pub async fn says(&self, chat: &Value, words: &str) -> Value {
        let is = |v: &Value| v["status"] == "idle" && v["entries"].to_string().contains(words);
        self.until(chat, words, is).await
    }
}
