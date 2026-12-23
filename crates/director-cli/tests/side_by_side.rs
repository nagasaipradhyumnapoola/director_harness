//! Agents side by side through `director serve` (ADR-054): each gets its own
//! workspace, and what collides is settled by the agent whose work it is,
//! told in its own terminal. The user's folder never holds a conflict.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

/// Settles a merge whenever it is told anything, as an agent would.
fn install(bin: &Path) {
    if cfg!(windows) {
        std::fs::write(
            bin.join("aider.cmd"),
            "@echo off\r\n:more\r\nset line=\r\nset /p line=ready:\r\n\
             if not defined line goto more\r\n\
             git merge main\r\ncopy /y \"%SETTLED_9F2%\" list.txt\r\n\
             git commit -qam both\r\ngoto more\r\n",
        )
        .expect("write");
    } else {
        let p = bin.join("aider");
        std::fs::write(
            &p,
            "#!/bin/sh\nprintf 'ready:'\nwhile read -r line; do\n\
             git merge main\ncp \"$SETTLED_9F2\" list.txt\ngit commit -qam both\ndone\n",
        )
        .expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("mode");
        }
    }
}

fn git(dir: &Path, args: &[&str]) {
    let o = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "git {args:?}: {err}");
}

struct Api {
    base: String,
    token: String,
}

impl Api {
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

    /// Lands `name` and returns how that ended.
    async fn land(&self, lanes: &str, name: &str) -> Value {
        self.post(&format!("{lanes}/{name}/land"), json!({})).await;
        for _ in 0..400 {
            let v = self.get(lanes).await;
            let step = v["landings"][name].clone();
            if !matches!(step["phase"].as_str(), Some("landing" | "asked")) {
                return step;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("{name} never landed");
    }
}

/// A terminal's text, read until `done` shows.
async fn shows(api: &Api, path: &str, done: &str) -> String {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
    let url = format!("{}{path}", api.base.replacen("http", "ws", 1));
    let mut req = url.into_client_request().expect("request");
    req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        format!("director.v1, director-token.{}", api.token)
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
    })
    .await;
    assert!(r.is_ok(), "never saw {done:?} in {out:?}");
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_that_change_the_same_line_both_land_and_the_user_sees_no_conflict() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (home, repo, bin) = (
        tmp.path().join("home"),
        tmp.path().join("app"),
        tmp.path().join("bin"),
    );
    for d in [&home, &repo, &bin] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    install(&bin);
    let settled = tmp.path().join("settled.txt");
    std::fs::write(&settled, "one\nTWO by both\nthree\n").expect("write");
    let list = repo.join("list.txt");
    std::fs::write(&list, "one\ntwo\nthree\n").expect("write");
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

    let mut path = vec![bin];
    path.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let _serve = tokio::process::Command::new(
        std::env::var_os("DIRECTOR_TEST_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into()),
    )
    .args(["serve", "--port", "0"])
    .env("DIRECTOR_HOME", &home)
    .env("PATH", std::env::join_paths(path).expect("path"))
    .env("SETTLED_9F2", &settled)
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
    let api = Api {
        base: format!("http://127.0.0.1:{}/api/v1", port.expect("it serves")),
        token: std::fs::read_to_string(home.join("server").join("token")).expect("token"),
    };
    let p = api.post("/projects", json!({"repo": repo})).await;
    let id = p["id"].as_str().expect("id").to_owned();
    let (terminals, lanes) = (
        format!("/projects/{id}/terminals"),
        format!("/projects/{id}/lanes"),
    );

    // Each agent in a folder of its own.
    let open = |prompt: &str| json!({"agent": "aider", "new_workspace": true, "prompt": prompt, "cols": 900, "rows": 30});
    let place =
        |t: &Value| PathBuf::from(t["created"]["workspace"]["path"].as_str().expect("path"));
    let a = api.post(&terminals, open("")).await;
    assert_eq!(a["place"], "aider-1", "{a}");
    std::fs::write(place(&a).join("list.txt"), "one\nTWO by a\nthree\n").expect("write");
    // The second is told what the first is changing.
    let b = api.post(&terminals, open("change the list")).await;
    assert_eq!(b["place"], "aider-2", "{b}");
    let b_id = b["id"].as_str().expect("id");
    let said = shows(
        &api,
        &format!("{terminals}/{b_id}/attach?after=0"),
        "aider-1: list.txt",
    )
    .await;
    assert!(said.contains("change the list"), "{said:?}");
    std::fs::write(place(&b).join("list.txt"), "one\nTWO by b\nthree\n").expect("write");

    let v = api.get(&lanes).await;
    let first = &v["lanes"][0];
    assert_eq!(first["meets"][0]["clash"], json!(["list.txt"]), "{v}");

    let step = api.land(&lanes, "aider-1").await;
    assert_eq!(step["phase"], "landed", "{step}");
    // The other collides now. Its agent settles that, and nobody else.
    let step = api.land(&lanes, "aider-2").await;
    assert_eq!(step["phase"], "landed", "{step}");
    // Only the agent writes this, and only when it is asked to settle.
    let text = std::fs::read_to_string(&list).expect("list");
    assert_eq!(text, "one\nTWO by both\nthree\n");

    // Without an agent to ask, the user is, and nothing in the project moved.
    let c = api
        .post(&lanes, json!({"name": "mine", "from": "HEAD~1"}))
        .await;
    let at = PathBuf::from(c["workspace"]["path"].as_str().expect("path"));
    git(&at, &["reset", "-q", "--hard", "main~2"]);
    std::fs::write(at.join("list.txt"), "one\nother\nthree\n").expect("write");
    let step = api.land(&lanes, "mine").await;
    assert_eq!(step["phase"], "clash", "{step}");
    assert!(
        step["prompt"]
            .as_str()
            .is_some_and(|p| p.contains("git merge main")),
        "{step}"
    );
    assert_eq!(std::fs::read_to_string(&list).expect("list"), text);
    let inbox = api.get("/inbox").await.to_string();
    assert!(inbox.contains("aider-2 landed"), "{inbox}");
    assert!(inbox.contains("mine has not landed"), "{inbox}");

    // A workspace in use stays.
    let gone = format!("{lanes}/aider-2/remove");
    let (code, v) = api.send(&gone, Some(json!({}))).await;
    assert_eq!(code, 409, "{v}");
    api.post(&format!("{terminals}/{b_id}/close"), json!({}))
        .await;
    let mut code = 0;
    for _ in 0..50 {
        code = api.send(&gone, Some(json!({}))).await.0;
        if code == 200 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(code, 200);
    let (code, v) = api
        .send(&format!("{lanes}/mine/remove"), Some(json!({})))
        .await;
    // Its work was committed, so that stays on its branch.
    assert_eq!((code, &v["branch_deleted"]), (200, &json!(false)), "{v}");
}
