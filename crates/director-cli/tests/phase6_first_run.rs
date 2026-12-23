//! §161 Interface simplicity: a clean installation, driven only through the
//! local API the desktop app uses. A new user creates a project, connects a
//! model, has a conversation, completes a real task and reads why it counts
//! as verified, without touching anything internal.
//!
//! The model is a scripted OpenAI-compatible server on loopback; the task
//! runs in the real `director` binary started by the API.

use std::time::Duration;

use axum::Json;
use axum::routing::post;
use director_server::{Config, bind, serve};
use serde_json::{Value, json};

/// The program under test. `DIRECTOR_TEST_BIN` names it when the tests were
/// built on another system than they run on.
fn program() -> std::path::PathBuf {
    std::env::var_os("DIRECTOR_TEST_BIN")
        .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), Into::into)
}

/// A model that writes the file when it may, then says so; with no write
/// tool (the Advisor) it gives advice.
async fn scripted(Json(req): Json<Value>) -> Json<Value> {
    let tools: Vec<&str> = req["tools"]
        .as_array()
        .map(|t| {
            t.iter()
                .filter_map(|t| t["function"]["name"].as_str())
                .collect()
        })
        .unwrap_or_default();
    let messages = req["messages"].as_array().cloned().unwrap_or_default();
    let wrote = messages.iter().any(|m| m["role"] == "tool");
    let message = if tools.contains(&"write_file") && !wrote {
        json!({"role": "assistant", "content": null, "tool_calls": [{
            "id": "call_1", "type": "function",
            "function": {"name": "write_file",
                         "arguments": "{\"path\":\"greeting.txt\",\"content\":\"hello\\n\"}"}}]})
    } else if tools.contains(&"write_file") {
        json!({"role": "assistant", "content": "Created greeting.txt with the greeting."})
    } else {
        json!({"role": "assistant",
               "content": "Start with the check: the file must exist. Then write greeting.txt."})
    };
    let finish = if message["tool_calls"].is_array() {
        "tool_calls"
    } else {
        "stop"
    };
    Json(json!({
        "choices": [{"message": message, "finish_reason": finish}],
        "usage": {"prompt_tokens": 50, "completion_tokens": 10}
    }))
}

struct Api {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl Api {
    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Value {
        let mut r = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.token);
        if let Some(b) = body {
            r = r.json(&b);
        }
        let resp = r.send().await.expect("request");
        let code = resp.status();
        let v: Value = resp.json().await.expect("json");
        assert!(code.is_success(), "{path}: {code} {v}");
        v
    }
    async fn get(&self, path: &str) -> Value {
        self.call(reqwest::Method::GET, path, None).await
    }
    async fn post(&self, path: &str, body: Value) -> Value {
        self.call(reqwest::Method::POST, path, Some(body)).await
    }
}

#[tokio::test]
async fn s161_a_new_user_reaches_a_verified_result_through_the_app_api() {
    let tmp = tempfile::tempdir().expect("tmp");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("hello-app");
    std::fs::create_dir_all(&repo).expect("repo");

    let model = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let model_url = format!("http://{}/v1", model.local_addr().expect("addr"));
    tokio::spawn(async move {
        let app = axum::Router::new().route("/v1/chat/completions", post(scripted));
        axum::serve(model, app).await.expect("model server");
    });

    let (listener, state) = bind(Config {
        home: home.clone(),
        exe: program(),
        addr: "127.0.0.1:0".parse().expect("addr"),
        keys: Some(std::sync::Arc::new(
            director_providers::keys::MemoryKeys::default(),
        )),
    })
    .await
    .expect("bind api");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(serve(listener, state, std::future::pending()));
    let api = Api {
        base: format!("http://127.0.0.1:{port}/api/v1"),
        token: std::fs::read_to_string(home.join("server").join("token")).expect("token"),
        http: reqwest::Client::new(),
    };

    // A clean installation has nothing in it.
    assert_eq!(api.get("/projects").await, json!([]));

    // 1. Create a project.
    let project = api.post("/projects", json!({"repo": repo})).await;
    let id = project["id"].as_str().expect("id").to_owned();
    assert_eq!(project["name"], "hello-app");

    // 2. Connect a model.
    let connected = api
        .post(
            "/providers/connect",
            json!({"preset": "openai-compatible", "account": "local",
                   "base_url": model_url, "default_model": "scripted"}),
        )
        .await;
    let model_ref = connected["model_ref"]
        .as_str()
        .expect("model ref")
        .to_owned();
    assert_eq!(model_ref, "local@openai-compatible/scripted");

    // 3. Start a conversation.
    let chat = api
        .post(
            &format!("/projects/{id}/advisor/ask"),
            json!({"message": "How should I add a greeting file?", "model": model_ref}),
        )
        .await;
    assert!(
        chat["reply"]
            .as_str()
            .expect("reply")
            .contains("greeting.txt"),
        "{chat}"
    );

    // 4. Complete a real task, checked by a command that fails until the
    //    work is done.
    let check = if cfg!(windows) {
        "type greeting.txt"
    } else {
        "cat greeting.txt"
    };
    let started = api
        .post(
            &format!("/projects/{id}/runs"),
            json!({"task": "Create greeting.txt containing hello", "model": model_ref,
                   "checks": [check]}),
        )
        .await;
    let log = started["log"].as_str().expect("log").to_owned();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    let task = loop {
        let tasks = api.get(&format!("/projects/{id}/tasks")).await;
        if let Some(t) = tasks.as_array().and_then(|t| t.first()) {
            let s = t["state"].as_str().unwrap_or_default();
            if matches!(
                s,
                "VERIFIED"
                    | "FAILED"
                    | "PARTIALLY_VERIFIED"
                    | "COMPLETED_WITH_LIMITATIONS"
                    | "BLOCKED"
            ) {
                break t.clone();
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the run did not finish; its log:\n{}",
            std::fs::read_to_string(&log).unwrap_or_default()
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    let run_log = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(task["state"], "VERIFIED", "{task}\n{run_log}");
    assert_eq!(
        std::fs::read_to_string(repo.join("greeting.txt"))
            .expect("the work")
            .trim(),
        "hello"
    );

    // 5. Understand the verification result: the task says what was checked
    //    and that it passed, in data the app shows as is.
    let detail = api
        .get(&format!(
            "/projects/{id}/tasks/{}",
            task["id"].as_str().expect("id")
        ))
        .await;
    let evidence = detail["evidence"].to_string();
    assert!(evidence.contains("greeting.txt"), "{detail}");
    let island = api.get("/status").await;
    assert_eq!(island["done"], 1, "{island}");
    assert_eq!(
        island["top"]["objective"],
        "Create greeting.txt containing hello"
    );
}

/// A run started from the app can be listed and stopped from the app.
#[tokio::test]
async fn a_run_started_through_the_api_can_be_cancelled() {
    let tmp = tempfile::tempdir().expect("tmp");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("slow-app");
    std::fs::create_dir_all(&repo).expect("repo");

    // A model that never answers keeps the run going until it is stopped.
    let model = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let model_url = format!("http://{}/v1", model.local_addr().expect("addr"));
    tokio::spawn(async move {
        let app = axum::Router::new().route(
            "/v1/chat/completions",
            post(|| async {
                tokio::time::sleep(Duration::from_secs(600)).await;
                Json(json!({}))
            }),
        );
        axum::serve(model, app).await.expect("model server");
    });

    let (listener, state) = bind(Config {
        home: home.clone(),
        exe: program(),
        addr: "127.0.0.1:0".parse().expect("addr"),
        keys: Some(std::sync::Arc::new(
            director_providers::keys::MemoryKeys::default(),
        )),
    })
    .await
    .expect("bind api");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(serve(listener, state, std::future::pending()));
    let api = Api {
        base: format!("http://127.0.0.1:{port}/api/v1"),
        token: std::fs::read_to_string(home.join("server").join("token")).expect("token"),
        http: reqwest::Client::new(),
    };
    let id = api.post("/projects", json!({"repo": repo})).await["id"]
        .as_str()
        .expect("id")
        .to_owned();
    api.post(
        "/providers/connect",
        json!({"preset": "openai-compatible", "account": "slow",
               "base_url": model_url, "default_model": "hangs"}),
    )
    .await;
    let started = api
        .post(
            &format!("/projects/{id}/runs"),
            json!({"task": "Wait forever", "model": "slow@openai-compatible/hangs"}),
        )
        .await;
    let run = started["run"].as_str().expect("run").to_owned();
    let runs = api.get(&format!("/projects/{id}/runs")).await;
    assert_eq!(runs[0]["id"], run.as_str());
    assert_eq!(runs[0]["status"], "running");

    api.post(&format!("/projects/{id}/runs/{run}/cancel"), json!({}))
        .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let runs = api.get(&format!("/projects/{id}/runs")).await;
        if runs[0]["status"] == "cancelled" {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{runs}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    // A second cancel finds nothing to stop.
    let r = api
        .http
        .post(format!("{}/projects/{id}/runs/{run}/cancel", api.base))
        .bearer_auth(&api.token)
        .send()
        .await
        .expect("cancel again");
    assert_eq!(r.status().as_u16(), 409);
}
