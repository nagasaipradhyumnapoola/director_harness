//! RSI through the real `director serve` (ADR-048): the app sees what RSI
//! works towards and its archive, turns it on and off, starts a cycle as a
//! listed run, schedules cycles as automations, and promotes candidates.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

fn director_bin() -> PathBuf {
    std::env::var_os("DIRECTOR_TEST_BIN")
        .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from)
}

fn director(home: &Path, repo: &Path, args: &[&str]) {
    let out = std::process::Command::new(director_bin())
        .args(args)
        .arg("--repo")
        .arg(repo)
        .env("DIRECTOR_HOME", home)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("director");
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

struct Api {
    base: String,
    token: String,
    http: reqwest::Client,
    _child: tokio::process::Child,
}

impl Api {
    async fn start(home: &Path) -> Self {
        let child = tokio::process::Command::new(director_bin())
            .args(["serve", "--port", "0"])
            .env("DIRECTOR_HOME", home)
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("serve");
        let info = home.join("server").join("server.json");
        for _ in 0..200 {
            if let Some(v) = std::fs::read(&info)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            {
                return Self {
                    base: format!("http://127.0.0.1:{}/api/v1", v["port"]),
                    token: std::fs::read_to_string(home.join("server").join("token"))
                        .expect("token"),
                    http: reqwest::Client::new(),
                    _child: child,
                };
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("the server did not start");
    }

    async fn send(&self, r: reqwest::RequestBuilder) -> (u16, Value) {
        let r = r.bearer_auth(&self.token).send().await.expect("request");
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    async fn get(&self, path: &str) -> Value {
        let (code, v) = self
            .send(self.http.get(format!("{}{path}", self.base)))
            .await;
        assert_eq!(code, 200, "{path}: {v}");
        v
    }

    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        self.send(self.http.post(format!("{}{path}", self.base)).json(&body))
            .await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_app_sees_and_controls_rsi_and_starts_cycles() {
    let tmp = tempfile::tempdir().expect("tmp");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).expect("repo");
    let api = Api::start(&home).await;
    let (code, p) = api.post("/projects", json!({ "repo": repo })).await;
    assert_eq!(code, 200, "{p}");
    let id = p["id"].as_str().expect("id").to_owned();
    let rsi = format!("/projects/{id}/rsi");

    // Not set up: the app says so.
    assert_eq!(api.get(&rsi).await["config"], Value::Null);

    director(
        &home,
        &repo,
        &["rsi", "set", "--objective", "Raise the score"],
    );
    director(
        &home,
        &repo,
        &[
            "rsi",
            "metric",
            "add",
            "score",
            "--command",
            "echo 5",
            "--number",
            "--primary",
        ],
    );
    let v = api.get(&rsi).await;
    assert_eq!(v["config"]["objective"], "Raise the score");
    assert_eq!(v["config"]["enabled"], false);
    assert_eq!(v["mode"], "independent");
    assert_eq!(v["running"], false);

    let (code, v) = api
        .post(&format!("{rsi}/control"), json!({"action": "enable"}))
        .await;
    assert_eq!((code, v["enabled"].clone()), (200, json!(true)), "{v}");
    // No model yet: nothing starts.
    let (code, v) = api.post(&format!("{rsi}/run"), json!({})).await;
    assert_eq!(code, 400, "{v}");
    assert!(
        v["error"].as_str().unwrap_or("").contains("needs a model"),
        "{v}"
    );

    // With a model, a cycle starts as a run the app lists.
    director(
        &home,
        &repo,
        &["rsi", "set", "--model", "nobody@openai-compatible/none"],
    );
    let (code, v) = api.post(&format!("{rsi}/run"), json!({})).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["task"], "RSI cycle");
    let runs = api.get(&format!("/projects/{id}/runs")).await;
    assert!(
        runs.as_array()
            .expect("runs")
            .iter()
            .any(|r| r["id"] == v["id"]),
        "{runs}"
    );

    // Off: no new cycle.
    let (code, _) = api
        .post(&format!("{rsi}/control"), json!({"action": "disable"}))
        .await;
    assert_eq!(code, 200);
    let (code, v) = api.post(&format!("{rsi}/run"), json!({})).await;
    assert_eq!(code, 400, "{v}");

    // Cycles on a schedule.
    let (code, v) = api
        .post(
            &format!("/projects/{id}/automations"),
            json!({"name": "nightly-rsi", "schedule": "0 2 * * *", "rsi": true}),
        )
        .await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["rsi"], true);
    assert_eq!(v["task"], "RSI cycle");

    let (code, v) = api
        .post(&format!("{rsi}/strategy"), json!({"action": "stop"}))
        .await;
    assert_eq!((code, v["stopped"].clone()), (200, json!(false)), "{v}");
    let (code, v) = api
        .post(&format!("{rsi}/candidates/k-none/promote"), json!({}))
        .await;
    assert_eq!(code, 404, "{v}");
}
