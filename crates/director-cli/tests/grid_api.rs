//! What the app's agent grid stands on (ADR-055): runs in workspaces of
//! their own with their output, the Orchestrator and RSI set up and started
//! from the app, and work of runs that collides settled by who did it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::{Json, routing::post};
use director_server::{Config, bind, serve};
use futures_util::future::join_all;
use serde_json::{Value, json};

fn call(id: &str, tool: &str, args: &Value) -> Value {
    json!({ "role": "assistant", "content": null, "tool_calls": [{
        "id": id, "type": "function",
        "function": { "name": tool, "arguments": args.to_string() }
    }]})
}

/// Writes what the task says to list.txt. Asked to bring its work up to
/// date, it merges and keeps both changes.
async fn scripted(Json(req): Json<Value>) -> Json<Value> {
    let messages = req["messages"].as_array().expect("messages");
    let all = messages
        .iter()
        .filter_map(|m| m["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let step = messages.iter().filter(|m| m["role"] == "tool").count();
    let edit = |old: &str, new: &str| {
        let args = json!({ "path": "list.txt", "old_text": old, "new_text": new });
        call("e", "edit_file", &args)
    };
    let shell = |c: &str| call("s", "run_command", &json!({ "command": c }));
    let message = if all.contains("run `git merge main`") {
        // Both sides stay, whatever they are.
        match step {
            0 => shell("git -c merge.default=union merge --no-edit main"),
            _ => json!({ "role": "assistant", "content": "Both changes are in." }),
        }
    } else if let Some(n) = (1..=5).find(|n| step == 0 && all.contains(&format!("add line {n}"))) {
        tokio::time::sleep(Duration::from_secs(3)).await;
        edit("two", &format!("two\nline {n}"))
    } else if step == 0 && all.contains("write A") {
        // Long enough to be seen at work.
        tokio::time::sleep(Duration::from_secs(5)).await;
        edit("two", "TWO by a")
    } else if step == 0 && all.contains("write B") {
        edit("two", "TWO by b")
    } else {
        json!({ "role": "assistant", "content": "Done." })
    };
    Json(json!({
        "choices": [{ "message": message, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
    }))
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

struct World {
    api: String,
    token: String,
    http: reqwest::Client,
    repo: PathBuf,
    id: String,
    model: String,
    _tmp: tempfile::TempDir,
}

impl World {
    async fn new() -> Self {
        let tmp = tempfile::tempdir().expect("tmp");
        let (home, repo) = (tmp.path().join("home"), tmp.path().join("app"));
        std::fs::create_dir_all(&repo).expect("repo");
        std::fs::write(repo.join("list.txt"), "one\ntwo\nthree\n").expect("write");
        git(&repo, &["init", "-q", "-b", "main"]);
        for (k, v) in [
            ("user.name", "t"),
            ("user.email", "t@example.invalid"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
            ("merge.conflictStyle", "merge"),
        ] {
            git(&repo, &["config", k, v]);
        }
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "first"]);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let url = format!("http://{}/v1", l.local_addr().expect("addr"));
        let app = axum::Router::new().route("/v1/chat/completions", post(scripted));
        tokio::spawn(async move { axum::serve(l, app).await.expect("model") });
        let (listener, state) = bind(Config {
            home: home.clone(),
            exe: std::env::var_os("DIRECTOR_TEST_BIN")
                .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from),
            addr: "127.0.0.1:0".parse().expect("addr"),
            keys: Some(Arc::new(director_providers::keys::MemoryKeys::default())),
        })
        .await
        .expect("api");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(serve(listener, state, std::future::pending()));
        let mut w = Self {
            api: format!("http://127.0.0.1:{port}/api/v1"),
            token: std::fs::read_to_string(home.join("server").join("token")).expect("token"),
            http: reqwest::Client::new(),
            repo: repo.clone(),
            id: String::new(),
            model: String::new(),
            _tmp: tmp,
        };
        let p = w.post("/projects", json!({ "repo": repo })).await;
        p["id"].as_str().expect("id").clone_into(&mut w.id);
        let m = json!({ "preset": "openai-compatible", "account": "local",
            "base_url": url, "default_model": "scripted" });
        let m = w.post("/providers/connect", m).await;
        m["model_ref"]
            .as_str()
            .expect("ref")
            .clone_into(&mut w.model);
        w
    }

    fn at(&self, rest: &str) -> String {
        format!("/projects/{}{rest}", self.id)
    }

    async fn send(&self, path: &str, b: Option<Value>) -> (u16, Value) {
        let url = format!("{}{path}", self.api);
        let r = match b {
            Some(b) => self.http.post(url).json(&b),
            None => self.http.get(url),
        };
        let r = r.bearer_auth(&self.token).send().await.expect("request");
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
    async fn get(&self, path: &str) -> Value {
        let (code, v) = self.send(path, None).await;
        assert_eq!(code, 200, "{path}: {v}");
        v
    }
    async fn post(&self, path: &str, b: Value) -> Value {
        let (code, v) = self.send(path, Some(b)).await;
        assert_eq!(code, 200, "{path}: {v}");
        v
    }

    /// Follows a run to its end, as the app does.
    async fn follow(&self, run: &str) -> (Vec<Value>, Value) {
        let (mut after, mut events, mut result) = (String::new(), Vec::new(), Value::Null);
        for _ in 0..600 {
            let v = self
                .get(&self.at(&format!("/runs/{run}/output{after}")))
                .await;
            events.extend(v["events"].as_array().expect("events").clone());
            if !v["result"].is_null() {
                result = v["result"].clone();
            }
            after = format!("?after={}", v["cursor"]);
            if v["run"]["status"] != "running" {
                return (events, result);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("{run} never ended");
    }

    async fn land(&self, name: &str) -> Value {
        self.post(&self.at(&format!("/lanes/{name}/land")), json!({}))
            .await;
        for _ in 0..600 {
            let step = self.get(&self.at("/lanes")).await["landings"][name].clone();
            if !matches!(step["phase"].as_str(), Some("landing" | "asked")) {
                return step;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("{name} never landed");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_side_by_side_are_the_projects_and_settle_what_collides() {
    let w = World::new().await;
    let new = |task: &str| json!({ "task": task, "model": w.model, "new_workspace": true });
    let (code, v) = w.send(&w.at("/runs"), Some(json!({ "task": "x" }))).await;
    assert_eq!(code, 400, "{v}");
    let a = w.post(&w.at("/runs"), new("write A")).await;
    // Not while it works.
    let (code, v) = w.send(&w.at("/lanes/task-1/land"), Some(json!({}))).await;
    assert_eq!(code, 409, "{v}");
    let b = w.post(&w.at("/runs"), new("write B")).await;
    assert_eq!(
        (&a["place"], &b["place"]),
        (&json!("task-1"), &json!("task-2"))
    );

    for r in [&a, &b] {
        let (events, result) = w.follow(r["run"].as_str().expect("run")).await;
        assert!(
            events.iter().any(|e| e["kind"] == "tool_requested"),
            "{events:?}"
        );
        let state = result["state"].as_str().unwrap_or_default();
        assert!(
            matches!(
                state,
                "VERIFIED" | "PARTIALLY_VERIFIED" | "COMPLETED_WITH_LIMITATIONS"
            ),
            "{result}"
        );
    }
    // Both are the project's, and no project of their own.
    let runs = w.get(&w.at("/runs")).await;
    assert_eq!(runs.as_array().map(Vec::len), Some(2), "{runs}");
    assert_eq!(runs[0]["what"], "task");
    assert_eq!(runs[0]["model"], w.model.as_str());
    assert!(runs[0]["ended_at"].is_string(), "{runs}");
    let all = w.get("/projects").await;
    assert_eq!(all.as_array().map(Vec::len), Some(1), "{all}");
    let tasks = w.get(&w.at("/tasks")).await.to_string();
    assert!(
        tasks.contains("write A") && tasks.contains("write B"),
        "{tasks}"
    );
    // The folder of the user did not change.
    let list = w.repo.join("list.txt");
    let read = || std::fs::read_to_string(&list).expect("list");
    assert_eq!(read(), "one\ntwo\nthree\n");

    let step = w.land("task-1").await;
    assert_eq!(step["phase"], "landed", "{step}");
    assert_eq!(read(), "one\nTWO by a\nthree\n");
    let step = w.land("task-2").await;
    assert_eq!(step["phase"], "landed", "{step}");
    // The model writes this only when it is asked to settle the collision.
    assert_eq!(read(), "one\nTWO by b\nTWO by a\nthree\n");
}

/// The Orchestrator, RSI and five agents at once in one project. All five
/// change the same place and land at the same moment, and no conflict is
/// left for the user.
#[tokio::test(flavor = "multi_thread")]
async fn seven_work_at_once_and_everything_lands() {
    let w = World::new().await;
    let set = json!({ "model": w.model, "max_workers": 2, "checks": ["echo ok"] });
    w.post(&w.at("/orchestrator/settings"), set).await;
    let set = json!({ "objective": "Raise the score", "model": w.model, "number": true,
        "measure": "echo 5", "max_iterations": 1 });
    w.post(&w.at("/rsi/setup"), set).await;

    let mut starts = vec![
        (w.at("/orchestrator/start"), json!({ "goal": "say hello" })),
        (w.at("/rsi/run"), json!({})),
    ];
    starts.extend((1..=5).map(|n| {
        let b = json!({ "task": format!("add line {n}"), "model": w.model, "new_workspace": true });
        (w.at("/runs"), b)
    }));
    let started = join_all(starts.into_iter().map(|(at, b)| {
        let w = &w;
        async move { w.post(&at, b).await }
    }))
    .await;
    // Each is an agent of its own, all in this project.
    let runs = w.get(&w.at("/runs")).await;
    let count = |what: &str| {
        let all = runs.as_array().expect("runs");
        all.iter().filter(|r| r["what"] == what).count()
    };
    assert_eq!(
        (count("orchestrator"), count("rsi"), count("task")),
        (1, 1, 5),
        "{runs}"
    );
    let ids = started
        .iter()
        .map(|r| r["run"].as_str().or(r["id"].as_str()).expect("id"));
    join_all(ids.map(|id| w.follow(id))).await;

    let places = started.iter().filter_map(|r| r["place"].as_str());
    let steps = join_all(places.map(|name| w.land(name))).await;
    assert_eq!(steps.len(), 5);
    for step in steps {
        assert_eq!(step["phase"], "landed", "{step}");
    }
    let text = std::fs::read_to_string(w.repo.join("list.txt")).expect("list");
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort_unstable();
    let all = [
        "line 1", "line 2", "line 3", "line 4", "line 5", "one", "three", "two",
    ];
    assert_eq!(lines, all, "{text}");
}

/// Three at the same task: their work is compared, one lands, and the other
/// two are put away with their work on a branch.
#[tokio::test(flavor = "multi_thread")]
async fn three_race_and_the_one_that_is_picked_lands() {
    let w = World::new().await;
    let runs = join_all((1..=3).map(|n| {
        let b = json!({ "task": format!("add line {n}"), "model": w.model, "new_workspace": true });
        let w = &w;
        async move { w.post(&w.at("/runs"), b).await }
    }))
    .await;
    let places: Vec<&str> = runs
        .iter()
        .map(|r| r["place"].as_str().expect("place"))
        .collect();
    let races = w.at("/races");
    let one = json!({ "task": "add a line", "places": [places[0], places[0]] });
    assert_eq!(w.send(&races, Some(one)).await.0, 400);
    let all = json!({ "task": "add a line", "places": places });
    let race = w.post(&races, all.clone()).await;
    let (code, v) = w.send(&races, Some(all)).await;
    assert_eq!(code, 400, "compared already: {v}");
    let pick = format!("{races}/{}/pick", race["id"].as_str().expect("id"));
    let (code, v) = w.send(&pick, Some(json!({ "name": places[1] }))).await;
    assert_eq!(code, 409, "it still works: {v}");
    let (code, v) = w.send(&pick, Some(json!({ "name": "other" }))).await;
    assert_eq!(code, 404, "{v}");
    join_all(
        runs.iter()
            .map(|r| w.follow(r["run"].as_str().expect("id"))),
    )
    .await;

    // Another could go on with any of them, told what this one did.
    let run = runs[0]["run"].as_str().expect("id");
    let h = w.get(&w.at(&format!("/handoff?run={run}"))).await;
    let text = h["text"].as_str().expect("text");
    assert!(
        text.contains("add line 1") && text.ends_with("--- Next request\n"),
        "{h}"
    );
    assert_eq!(h["messages"], 0, "a model keeps no session: {h}");
    assert_eq!(w.send(&w.at("/handoff?run=nobody"), None).await.0, 404);
    assert_eq!(w.send(&w.at("/handoff"), None).await.0, 400);

    let d = w.get(&w.at(&format!("/lanes/{}/diff", places[1]))).await;
    let d = d["diff"].as_str().expect("diff");
    assert!(d.contains("+line 2") && !d.contains("line 1"), "{d}");
    w.post(&pick, json!({ "name": places[1] })).await;
    let mut left = Value::Null;
    for _ in 0..300 {
        left = w.get(&w.at("/lanes")).await;
        if left["lanes"].as_array().map(Vec::len) == Some(1) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(left["lanes"][0]["name"], places[1], "{left}");
    assert_eq!(left["lanes"].as_array().map(Vec::len), Some(1), "{left}");
    assert_eq!(left["races"], json!([]), "{left}");
    let text = std::fs::read_to_string(w.repo.join("list.txt")).expect("list");
    assert_eq!(text, "one\ntwo\nline 2\nthree\n");
    // What the others did can still be had.
    let kept = std::process::Command::new("git")
        .arg("-C")
        .arg(&w.repo)
        .args(["show", &format!("director/{}:list.txt", places[0])])
        .output()
        .expect("git");
    let kept = String::from_utf8_lossy(&kept.stdout).into_owned();
    assert_eq!(kept, "one\ntwo\nline 1\nthree\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_orchestrator_and_rsi_are_set_up_and_started_from_the_app() {
    let w = World::new().await;
    let start = w.at("/orchestrator/start");
    let (code, v) = w.send(&start, Some(json!({ "goal": "x" }))).await;
    assert_eq!(code, 400, "{v}");
    let set = w.at("/orchestrator/settings");
    let (code, v) = w.send(&set, Some(json!({ "model": "codex" }))).await;
    assert_eq!(code, 400, "{v}");
    let v = w
        .post(
            &set,
            json!({ "model": w.model, "max_workers": 2, "checks": [" ", "echo ok"] }),
        )
        .await;
    assert_eq!(v["settings"]["integration_checks"], json!(["echo ok"]));
    assert_eq!(v["settings"]["enabled"], false);
    // Agents may work, but only those there are, and only some may plan.
    let who =
        json!({ "worker_model": "agent/codex:gpt-5@high", "other_workers": [" ", "agent/claude"] });
    let v = w.post(&set, who).await;
    assert_eq!(v["settings"]["worker_model"], "agent/codex:gpt-5@high");
    assert_eq!(v["settings"]["other_workers"], json!(["agent/claude"]));
    for wrong in [
        json!({ "worker_model": "agent/nobody" }),
        json!({ "other_workers": ["agent/nobody"] }),
        json!({ "model": "agent/aider" }),
    ] {
        let (code, v) = w.send(&set, Some(wrong)).await;
        assert_eq!(code, 400, "{v}");
    }
    let usual = json!({ "worker_model": "", "other_workers": [] });
    let v = w.post(&set, usual).await;
    assert_eq!(v["settings"]["worker_model"], Value::Null, "{v}");
    let run = w.post(&start, json!({ "goal": "-- say hello" })).await;
    assert_eq!(run["what"], "orchestrator", "{run}");
    let (code, v) = w.send(&start, Some(json!({}))).await;
    assert_eq!(code, 409, "{v}");
    let b = w.get(&w.at("/orchestrator")).await;
    assert_eq!(b["settings"]["enabled"], true, "{b}");
    assert_eq!(b["run"], run["id"], "{b}");
    w.follow(run["id"].as_str().expect("id")).await;
    let b = w.get(&w.at("/orchestrator")).await;
    assert_eq!(b["goal"], "-- say hello", "{b}");
    assert_eq!(b["run"], Value::Null, "{b}");

    let rsi = w.at("/rsi/setup");
    let good = json!({ "objective": "Raise the score", "model": w.model, "number": true,
        "measure": "echo 5", "must_pass": ["echo ok"], "max_iterations": 1 });
    let mut bad = good.clone();
    bad["measure"] = json!(" ");
    let (code, v) = w.send(&rsi, Some(bad)).await;
    assert_eq!(code, 400, "{v}");
    assert_eq!(w.get(&w.at("/rsi")).await["config"], Value::Null);
    w.post(&rsi, good.clone()).await;
    let v = w.get(&w.at("/rsi")).await;
    assert_eq!(v["config"]["enabled"], true, "{v}");
    assert_eq!(v["valid"], Value::Null, "{v}");
    assert_eq!(v["config"]["metrics"][0]["primary"], true, "{v}");
    assert_eq!(v["config"]["metrics"][1]["mandatory"], true, "{v}");
    // Again changes it, and doubles nothing.
    w.post(&rsi, good).await;
    let v = w.get(&w.at("/rsi")).await;
    assert_eq!(v["config"]["metrics"].as_array().map(Vec::len), Some(2));

    let auto = json!({ "name": "nightly", "schedule": "0 2 * * *", "rsi": true });
    w.post(&w.at("/automations"), auto).await;
    w.post(&w.at("/automations/nightly/remove"), json!({}))
        .await;
    assert_eq!(w.get(&w.at("/automations")).await, json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workspace_opens_its_own_terminals_once_the_user_allows_them() {
    let w = World::new().await;
    std::fs::create_dir_all(w.repo.join(".director")).expect("dir");
    let file = w.repo.join(".director/workspace.toml");
    std::fs::write(
        &file,
        "[[terminals]]\ntitle = 'Server'\ncommand = 'echo up-and-on'\n",
    )
    .expect("write");
    let at = format!("/projects/{}", w.id);
    let beside = async || {
        let all = w.get(&format!("{at}/terminals")).await;
        let all = all.as_array().cloned().expect("list");
        all.into_iter()
            .filter(|t| t["kind"] == "beside" && t["running"] == true)
            .collect::<Vec<_>>()
    };
    w.post(&format!("{at}/lanes"), json!({"name": "early"}))
        .await;
    assert!(beside().await.is_empty(), "nobody allowed it yet");

    let f = w.get(&format!("{at}/workspace-file")).await;
    assert_eq!(
        (&f["acts"], &f["trusted"]),
        (&json!(true), &json!(false)),
        "{f}"
    );
    let trust = format!("{at}/workspace-file/trust");
    let (code, _) = w.send(&trust, Some(json!({"digest": "of another"}))).await;
    assert_eq!(code, 400);
    w.post(&trust, json!({"digest": f["digest"]})).await;

    w.post(&format!("{at}/lanes"), json!({"name": "late"}))
        .await;
    let there = beside().await;
    assert_eq!(there.len(), 1, "{there:?}");
    assert_eq!(
        (&there[0]["title"], &there[0]["place"]),
        (&json!("Server"), &json!("late"))
    );
    w.post(&format!("{at}/lanes/late/remove"), json!({"force": false}))
        .await;
    assert!(beside().await.is_empty(), "it ends with its workspace");
}
