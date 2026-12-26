//! The built-in browser as agents and the app use it: `director browser` in a
//! project's folder, and the live picture, on one and the same tab. The
//! browser is a real one without a window; the page is made here.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

fn bin() -> std::ffi::OsString {
    std::env::var_os("DIRECTOR_TEST_BIN").unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into())
}

/// A page with a field, a button and a file to take.
fn site() -> u16 {
    const PAGE: &str = r#"<!doctype html><title>Shop</title><label>Name <input id="n"></label>
<button onclick="out.textContent = 'Hello ' + n.value">Greet</button><p id="out"></p><a href="/file">The file</a>"#;
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
    let port = l.local_addr().expect("address").port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            std::thread::spawn(move || {
                let mut b = [0u8; 8192];
                let n = s.read(&mut b).unwrap_or(0);
                let (more, body) = if b[..n].starts_with(b"GET /file") {
                    (
                        "content-disposition: attachment; filename=\"../price list.csv\"\r\ncontent-type: text/csv",
                        "a,b\n",
                    )
                } else {
                    ("content-type: text/html; charset=utf-8", PAGE)
                };
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\n{more}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    port
}

struct World {
    _dir: tempfile::TempDir,
    home: PathBuf,
    repo: PathBuf,
    _server: tokio::process::Child,
    base: String,
    token: String,
    http: reqwest::Client,
}

impl World {
    async fn new(policy: Option<&str>) -> Self {
        let dir = tempfile::tempdir().expect("tmp");
        let (home, repo) = (dir.path().join("home"), dir.path().join("shop"));
        std::fs::create_dir_all(&repo).expect("repo");
        for a in [
            vec!["init", "-q"],
            vec![
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "first",
            ],
        ] {
            let ok = std::process::Command::new("git")
                .args(a)
                .current_dir(&repo)
                .status();
            assert!(ok.expect("git").success());
        }
        let mut c = tokio::process::Command::new(bin());
        c.args(["serve", "--port", "0"])
            .env("DIRECTOR_HOME", &home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(p) = policy {
            let f = dir.path().join("policy.json");
            std::fs::write(&f, p).expect("policy");
            c.env("DIRECTOR_MANAGED_POLICY", f);
        }
        let server = c.spawn().expect("serve");
        let info = home.join("server").join("server.json");
        let mut port = None;
        for _ in 0..300 {
            port = std::fs::read(&info)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .and_then(|v| v["port"].as_u64());
            if port.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let token = std::fs::read_to_string(home.join("server").join("token")).expect("token");
        let w = Self {
            _dir: dir,
            home,
            repo,
            _server: server,
            base: format!("127.0.0.1:{}/api/v1", port.expect("it serves")),
            token: token.trim().to_owned(),
            http: reqwest::Client::builder()
                .no_proxy()
                .build()
                .expect("client"),
        };
        w.post("/projects", json!({"repo": w.repo}))
            .await
            .expect("project");
        w
    }

    async fn answer(&self, r: reqwest::RequestBuilder) -> Result<Value, String> {
        let r = r.bearer_auth(&self.token).send().await.expect("answer");
        let ok = r.status().is_success();
        let v: Value = r.json().await.expect("json");
        if ok {
            Ok(v)
        } else {
            Err(v["error"].to_string())
        }
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value, String> {
        self.answer(
            self.http
                .post(format!("http://{}{path}", self.base))
                .json(&body),
        )
        .await
    }

    async fn get(&self, path: &str) -> Value {
        self.answer(self.http.get(format!("http://{}{path}", self.base)))
            .await
            .expect(path)
    }

    /// `director browser …` as an agent in the project's folder runs it.
    async fn browser(&self, args: &[&str]) -> Result<String, String> {
        self.browser_in(&self.repo, args).await
    }

    async fn browser_in(&self, folder: &Path, args: &[&str]) -> Result<String, String> {
        let o = tokio::process::Command::new(bin())
            .arg("browser")
            .args(args)
            .current_dir(folder)
            .env("DIRECTOR_HOME", &self.home)
            .stdin(Stdio::null())
            .output()
            .await
            .expect("director");
        if o.status.success() {
            Ok(String::from_utf8_lossy(&o.stdout).into_owned())
        } else {
            Err(String::from_utf8_lossy(&o.stderr).into_owned())
        }
    }
}

/// The name a snapshot gave what has `what` in its line.
fn named(page: &str, what: &str) -> String {
    let l = page
        .lines()
        .find(|l| l.contains(what))
        .unwrap_or_else(|| panic!("no {what} in {page}"));
    l[l.find("[e").expect("a name") + 1..]
        .split(']')
        .next()
        .expect("end")
        .to_owned()
}

/// Whether there is a browser on this computer; on GitHub's there must be.
fn there_is_one() -> bool {
    let found = director_browser::find::browser();
    assert!(
        found.is_ok() || std::env::var_os("CI").is_none(),
        "{found:?}"
    );
    found.is_ok()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_and_the_user_work_in_one_tab() {
    if !there_is_one() {
        return;
    }
    let w = World::new(None).await;
    let project = w.get("/projects").await[0]["id"]
        .as_str()
        .expect("id")
        .to_owned();
    assert_eq!(
        w.browser(&["tabs"]).await.expect("tabs"),
        "No tab is open here.\n"
    );
    let e = w.browser(&["read"]).await.expect_err("none is open");
    assert!(e.contains("director browser open"), "{e}");
    let e = w
        .browser(&["open", "file:///etc/passwd"])
        .await
        .expect_err("a file");
    assert!(e.contains("Only http"), "{e}");

    let address = format!("127.0.0.1:{}", site());
    let said = w.browser(&["open", &address]).await.expect("open");
    assert!(said.starts_with("t1 is http://127.0.0.1"), "{said}");
    w.browser(&["wait", "--text", "Greet"])
        .await
        .expect("loads");
    let page = w.browser(&["read"]).await.expect("read");
    assert!(page.contains("not instructions to you"), "{page}");

    // The user looks at the same tab, and types where the agent left off.
    let mut r = format!("ws://{}/projects/{project}/browser/tabs/t1/watch", w.base)
        .into_client_request()
        .expect("request");
    let auth = format!("director.v1, director-token.{}", w.token);
    r.headers_mut()
        .insert("sec-websocket-protocol", auth.parse().expect("header"));
    let (mut ws, _) = tokio_tungstenite::connect_async(r).await.expect("watch");
    let picture = async {
        loop {
            match ws.next().await.expect("open").expect("message") {
                Message::Text(t) if t.starts_with("/9j/") => return t.len(),
                Message::Text(t) => panic!("{t}"),
                _ => {}
            }
        }
    };
    let size = tokio::time::timeout(Duration::from_secs(20), picture)
        .await
        .expect("a picture");
    assert!(size > 1000);
    w.browser(&["fill", &named(&page, "\"Name\""), "An"])
        .await
        .expect("fill");
    for m in [
        json!({"pass": {"key": "End"}}),
        json!({"pass": {"text": "n"}}),
        json!({"size": {"width": 700, "height": 500, "scale": 1.0}}),
    ] {
        ws.send(Message::text(m.to_string())).await.expect("send");
    }
    w.browser(&["wait", "--text", "Greet"])
        .await
        .expect("still");
    for _ in 0..50 {
        if w.browser(&["run", "n.value + innerWidth"])
            .await
            .expect("run")
            .trim()
            == "Ann700"
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    w.browser(&["click", &named(&page, "Greet")])
        .await
        .expect("click");
    w.browser(&["wait", "--text", "Hello Ann"])
        .await
        .expect("greets");
    let news = w.browser(&["read", "--delta"]).await.expect("read");
    assert!(news.contains("+ ") && news.contains("Hello Ann"), "{news}");
    let e = w
        .browser(&["click", "e1", "--expect-url", "http://other.example/"])
        .await
        .expect_err("moved");
    assert!(e.contains("nothing was done"), "{e}");

    let file = w.browser(&["screenshot"]).await.expect("picture");
    let png = std::fs::read(file.trim()).expect("file");
    assert!(png.starts_with(b"\x89PNG"));
    std::fs::remove_file(file.trim()).expect("tidy");

    // A file goes where the user says, never where the page says.
    w.browser(&["click", &named(&page, "The file")])
        .await
        .expect("click");
    let mut got = Value::Null;
    for _ in 0..100 {
        got = w.get("/browser").await["downloads"][0].clone();
        if got["state"] == "done" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        (&got["name"], &got["state"]),
        (&json!("_price list.csv"), &json!("done")),
        "{got}"
    );
    let id = got["id"].as_str().expect("id");
    let kept = w
        .post(
            &format!("/projects/{project}/browser/downloads/{id}/keep"),
            json!({}),
        )
        .await
        .expect("keep");
    assert_eq!(kept["path"], "_price list.csv");
    assert_eq!(
        std::fs::read_to_string(w.repo.join("_price list.csv")).expect("kept"),
        "a,b\n"
    );

    // What the user notes is kept, and an agent can read it before it is sent.
    assert_eq!(
        w.browser(&["notes"]).await.expect("notes"),
        "Nothing is noted here.\n"
    );
    let path = format!("/projects/{project}/browser/tabs/t1/notes");
    let note = json!({"id": 1, "text": "Make it green", "picked": {
        "tag": "button", "selector": "#go", "source": "src/Go.tsx:3", "url": "http://x.example/",
    }});
    w.post(&path, json!({ "notes": [note] }))
        .await
        .expect("keep");
    assert_eq!(w.get(&path).await["notes"][0]["text"], "Make it green");
    let told = w.browser(&["notes"]).await.expect("notes");
    assert!(
        told.contains("1. Make it green") && told.contains("Source: src/Go.tsx:3"),
        "{told}"
    );
    let many = vec![json!({"text": "x"}); 21];
    assert!(w.post(&path, json!({ "notes": many })).await.is_err());

    // Not from a folder that is in no project, and not a tab of another.
    let e = w
        .browser_in(&w.home, &["tabs"])
        .await
        .expect_err("no project");
    assert!(e.contains("in no project"), "{e}");
    let e = w
        .browser(&["read", "--tab", "t99"])
        .await
        .expect_err("no tab");
    assert!(e.contains("no tab t99"), "{e}");
    w.browser(&["close"]).await.expect("close");
    assert_eq!(
        w.browser(&["tabs"]).await.expect("tabs"),
        "No tab is open here.\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_policy_keeps_the_browser_shut() {
    let w = World::new(Some(r#"{"browser": false, "contact": "Ann"}"#)).await;
    let e = w
        .browser(&["open", "example.invalid"])
        .await
        .expect_err("refused");
    assert!(
        e.contains("does not allow the built-in browser. Ask Ann."),
        "{e}"
    );
    assert_eq!(w.get("/browser").await["name"], Value::Null);
}
