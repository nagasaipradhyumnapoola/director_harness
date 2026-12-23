//! `director orchestrate` through the real binary: settings, a plan added
//! by hand, a worker in an isolated copy driven by a scripted model over
//! HTTP, integration that waits for the user's approval, and refusals.

use std::{path::PathBuf, time::Duration};

use axum::{Json, routing::post};
use serde_json::{Value, json};

/// The program under test. `DIRECTOR_TEST_BIN` names it when the tests were
/// built on another system than they run on.
fn program() -> std::path::PathBuf {
    std::env::var_os("DIRECTOR_TEST_BIN")
        .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), Into::into)
}

/// A worker model: writes notes.txt once, then reports.
async fn scripted(Json(req): Json<Value>) -> Json<Value> {
    let wrote = req["messages"]
        .as_array()
        .is_some_and(|m| m.iter().any(|m| m["role"] == "tool"));
    let message = if wrote {
        json!({"role": "assistant", "content": "notes.txt says NOTES."})
    } else {
        json!({"role": "assistant", "content": null, "tool_calls": [{
            "id": "call_1", "type": "function",
            "function": {"name": "write_file",
                         "arguments": "{\"path\":\"notes.txt\",\"content\":\"NOTES\\n\"}"}}]})
    };
    let finish = if wrote { "stop" } else { "tool_calls" };
    Json(json!({
        "choices": [{"message": message, "finish_reason": finish}],
        "usage": {"prompt_tokens": 40, "completion_tokens": 8}
    }))
}

struct Env {
    home: PathBuf,
    repo: PathBuf,
}

impl Env {
    fn command(&self, args: &[&str]) -> tokio::process::Command {
        let mut c = tokio::process::Command::new(program());
        c.arg("orchestrate")
            .args(args)
            .arg("--repo")
            .arg(&self.repo)
            .env("DIRECTOR_HOME", &self.home);
        c
    }

    /// Another `director` command on the same project, with JSON output.
    async fn other(&self, args: &[&str]) -> Value {
        let out = tokio::process::Command::new(program())
            .args(args)
            .arg("--json")
            .arg("--repo")
            .arg(&self.repo)
            .env("DIRECTOR_HOME", &self.home)
            .output()
            .await
            .expect("director");
        assert!(out.status.success(), "{args:?}: {out:?}");
        serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)
    }

    async fn director(&self, args: &[&str]) -> (bool, String, String) {
        let out = self.command(args).output().await.expect("director");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    async fn ok(&self, args: &[&str]) -> String {
        let (ok, out, err) = self.director(args).await;
        assert!(
            ok,
            "orchestrate {args:?} failed\nstdout: {out}\nstderr: {err}"
        );
        out
    }

    async fn status(&self) -> Value {
        let out = self.ok(&["status", "--json"]).await;
        serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("{e}: {out}"))
    }
}

fn contains(word: &str, file: &str) -> String {
    if cfg!(windows) {
        format!("findstr /C:\"{word}\" {file}")
    } else {
        format!("grep -q '{word}' {file}")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn orchestrate_from_the_command_line() {
    let tmp = tempfile::tempdir().expect("tmp");
    let repo = tmp.path().join("app");
    std::fs::create_dir_all(&repo).expect("repo");
    std::fs::write(repo.join("notes.txt"), "draft\n").expect("write");
    let env = Env {
        home: tmp.path().join("home"),
        repo: repo.clone(),
    };
    let model = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}/v1", model.local_addr().expect("addr"));
    tokio::spawn(async move {
        let app = axum::Router::new().route("/v1/chat/completions", post(scripted));
        axum::serve(model, app).await.expect("model");
    });

    // Disabled until the user turns it on.
    let (ok, _, err) = env.director(&["run"]).await;
    assert!(!ok && err.contains("disabled"), "{err}");

    let check = contains("NOTES", "notes.txt");
    env.ok(&[
        "enable",
        "--worker-model",
        "ollama/scripted",
        "--base-url",
        &url,
        "--allow-check",
        &check,
        "--require-approval",
        "true",
    ])
    .await;
    let st = env.status().await;
    assert_eq!(st["settings"]["enabled"], true);
    assert_eq!(st["settings"]["allowed_checks"][0], check.as_str());

    // A goal needs the Orchestrator's own model.
    let (ok, _, err) = env.director(&["run", "--goal", "anything"]).await;
    assert!(!ok && err.contains("Orchestrator's model"), "{err}");

    // Work planned by hand; a dependency on an unknown item is refused.
    let (ok, _, err) = env
        .director(&[
            "plan",
            "--title",
            "x",
            "--objective",
            "y",
            "--check",
            &check,
            "--after",
            "t9",
        ])
        .await;
    assert!(!ok, "{err}");
    let out = env
        .ok(&[
            "plan",
            "--title",
            "notes",
            "--objective",
            "Make notes.txt say NOTES",
            "--check",
            &check,
        ])
        .await;
    assert!(out.contains("added t1"), "{out}");
    let (ok, _, err) = env.director(&["approve", "t1"]).await;
    assert!(!ok && err.contains("not waiting"), "{err}");

    // The project syncs after verified work.
    let storage = tmp.path().join("storage");
    env.other(&["versions", "init"]).await;
    let folder = storage.to_str().expect("path");
    env.other(&["cloud", "connect", "--device", "laptop", "folder", folder])
        .await;
    env.other(&["cloud", "sync", "verified"]).await;

    // The run waits for approval once the worker has verified its copy.
    let mut run = env.command(&["run"]).spawn().expect("run");
    let mut waited = 0;
    loop {
        let st = env.status().await;
        if st["items"][0]["status"] == "awaiting_approval" {
            break;
        }
        assert!(waited < 600, "never verified: {st:#}");
        waited += 1;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Not yet in the project, nor in the cloud.
    let cloud = env.other(&["cloud", "status"]).await;
    assert!(cloud["cloud_version"].is_null(), "{cloud}");
    assert_eq!(
        std::fs::read_to_string(repo.join("notes.txt")).expect("read"),
        "draft\n"
    );
    env.ok(&["approve", "t1"]).await;
    let status = tokio::time::timeout(Duration::from_secs(120), run.wait())
        .await
        .expect("the run ends")
        .expect("exit");
    assert!(status.success(), "{status:?}");
    assert_eq!(
        std::fs::read_to_string(repo.join("notes.txt"))
            .expect("read")
            .replace("\r\n", "\n"),
        "NOTES\n"
    );
    let st = env.status().await;
    assert_eq!(st["items"][0]["status"], "integrated");
    // The version that holds it, and passed its check, was pushed.
    let cloud = env.other(&["cloud", "status"]).await;
    assert_eq!(cloud["cloud_version"], cloud["local_version"], "{cloud}");
    assert!(cloud["cloud_version"].is_string(), "{cloud}");
    assert_eq!(st["workers"][0]["item"], "t1");
    let kinds: Vec<&str> = st["events"]
        .as_array()
        .expect("events")
        .iter()
        .filter_map(|e| e["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"task_completed"), "{kinds:?}");

    // Its worker's calls are in the costs, and count once there is a price.
    let costs = async || {
        let out = tokio::process::Command::new(program())
            .args(["costs", "--json"])
            .env("DIRECTOR_HOME", &env.home)
            .output()
            .await
            .expect("director");
        serde_json::from_slice::<Value>(&out.stdout).expect("json")
    };
    let v = costs().await;
    let part = &v["projects"][0]["parts"][0];
    assert_eq!(part["what"], "workers", "{v}");
    assert_eq!(
        (&part["count"], &part["without_cost"]),
        (&json!(2), &json!(2))
    );
    std::fs::write(
        env.home.join("prices.json"),
        r#"{"models":{"ollama/scripted":{"input_per_mtok":1e6,"output_per_mtok":1e6}}}"#,
    )
    .expect("write");
    let v = costs().await;
    let spent = v["projects"][0]["so_far"].as_f64().expect("number");
    assert!((spent - 96.0).abs() < 1e-6, "2 calls of 48 tokens: {v}");

    // Messages to the Orchestrator are recorded for its next turn.
    env.ok(&["say", "Prefer small changes"]).await;
    let msgs: Value =
        serde_json::from_str(env.ok(&["messages", "--json"]).await.trim()).expect("json");
    assert!(
        msgs.as_array()
            .expect("list")
            .iter()
            .any(|m| m["from"] == "user" && m["to"] == "orchestrator")
    );
    env.ok(&["disable"]).await;
    assert_eq!(env.status().await["settings"]["enabled"], false);
}
