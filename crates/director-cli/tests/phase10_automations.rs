//! Scheduled automations through the real `director serve` (ADR-046): a
//! window missed while the computer slept runs once within its grace period,
//! one past it is recorded as missed, and a precheck that finds nothing to
//! do starts nothing.

use std::path::{Path, PathBuf};

use chrono::{Duration, Local, Timelike, Utc};
use serde_json::{Value, json};

fn director_bin() -> PathBuf {
    std::env::var_os("DIRECTOR_TEST_BIN")
        .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from)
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

/// The cron line for one minute of the day, `ago` before now, local time.
fn at(ago: Duration) -> String {
    let t = Local::now() - ago;
    format!("{} {} * * *", t.minute(), t.hour())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missed_window_runs_once_and_a_precheck_can_say_no() {
    let tmp = tempfile::tempdir().expect("tmp");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).expect("repo");
    let api = Api::start(&home).await;
    let (code, p) = api.post("/projects", json!({ "repo": repo })).await;
    assert_eq!(code, 200, "{p}");
    let id = p["id"].as_str().expect("id").to_owned();
    let path = format!("/projects/{id}/automations");

    let add = |name: &str, schedule: String, precheck: Option<&str>| {
        json!({"name": name, "schedule": schedule, "task": format!("task of {name}"),
            "model": "nobody@openai-compatible/none", "precheck": precheck,
            "grace_minutes": 60})
    };
    // Its window was 3 minutes ago, while "asleep".
    let woke = add("woke", at(Duration::minutes(3)), None);
    // Its window was 3 hours ago: past the grace period.
    let late = add("late", at(Duration::hours(3)), None);
    // Due too, but there is nothing to do.
    let quiet = add("quiet", at(Duration::minutes(3)), Some("exit 1"));
    for a in [woke, late, quiet] {
        let (code, v) = api.post(&path, a).await;
        assert_eq!(code, 200, "{v}");
    }
    let (code, v) = api.post(&path, add("bad", "61 * * * *".into(), None)).await;
    assert_eq!(code, 400, "{v}");

    // Saving starts from now; pretend each was saved before it slept.
    let file = home
        .join("projects")
        .read_dir()
        .expect("projects")
        .flatten()
        .map(|e| e.path().join("automations.json"))
        .find(|f| f.is_file())
        .expect("automations.json");
    let mut all: Value =
        serde_json::from_slice(&std::fs::read(&file).expect("read")).expect("json");
    let before = (Utc::now() - Duration::hours(5)).to_rfc3339();
    for a in all.as_array_mut().expect("array") {
        a["handled"] = json!(before);
    }
    std::fs::write(&file, all.to_string()).expect("write");

    let what = |v: &Value, name: &str| -> String {
        v.as_array()
            .and_then(|a| a.iter().find(|x| x["name"] == name))
            .and_then(|x| x["last"]["what"].as_str())
            .unwrap_or("")
            .to_owned()
    };
    let mut v = Value::Null;
    for _ in 0..90 {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        v = api.get(&path).await;
        // Nobody serves its model, so its run is over soon after it began.
        if what(&v, "woke") == "failed"
            && what(&v, "late") == "missed"
            && what(&v, "quiet") == "nothing to do"
        {
            break;
        }
    }
    assert_eq!(
        (what(&v, "woke"), what(&v, "late"), what(&v, "quiet")),
        ("failed".into(), "missed".into(), "nothing to do".into()),
        "{v}"
    );

    // Once: one run, for the one that was due and had work, and no more
    // on the next look.
    tokio::time::sleep(std::time::Duration::from_secs(35)).await;
    let runs = api.get(&format!("/projects/{id}/runs")).await;
    let tasks: Vec<&str> = runs
        .as_array()
        .expect("runs")
        .iter()
        .filter_map(|r| r["task"].as_str())
        .collect();
    assert_eq!(tasks, vec!["task of woke"], "{runs}");

    // Run now: the precheck still decides.
    let (code, v) = api.post(&format!("{path}/quiet/run"), json!({})).await;
    assert_eq!(
        (code, v["what"].as_str()),
        (200, Some("nothing to do")),
        "{v}"
    );
    let (code, _) = api
        .send(api.http.delete(format!("{}{path}/late", api.base)))
        .await;
    assert_eq!(code, 200);
    assert_eq!(api.get(&path).await.as_array().map(Vec::len), Some(2));
}
