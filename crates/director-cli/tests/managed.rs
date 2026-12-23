//! The administrator's policy and the report, with the real program: what is
//! refused, what still works, and what a report leaves out.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

struct Here {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    policy: PathBuf,
    repo: PathBuf,
}

impl Here {
    fn new(policy: &str) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let (home, repo) = (tmp.path().join("home"), tmp.path().join("app"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        let file = tmp.path().join("policy.json");
        std::fs::write(&file, policy).unwrap();
        Self {
            _tmp: tmp,
            home,
            policy: file,
            repo,
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(
            std::env::var_os("DIRECTOR_TEST_BIN")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into()),
        );
        c.args(args)
            .env("DIRECTOR_HOME", &self.home)
            .env("DIRECTOR_MANAGED_POLICY", &self.policy)
            .env("DIRECTOR_TEST_API_KEY", "a-value-nobody-may-see")
            .current_dir(&self.repo)
            .stdin(Stdio::null());
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
}

struct Stop(Child);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn said(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

async fn api(home: &Path) -> (String, String) {
    for _ in 0..200 {
        let info = std::fs::read(home.join("server/server.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        if let Some(port) = info.and_then(|v| v["port"].as_u64()) {
            let token = std::fs::read_to_string(home.join("server/token")).unwrap();
            return (
                format!("http://127.0.0.1:{port}/api/v1"),
                token.trim().to_owned(),
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the server did not start");
}

#[tokio::test]
async fn what_the_administrator_forbids_is_refused_and_said() {
    let h = Here::new(
        r#"{"providers": ["ollama"], "agents": ["codex"], "cloud": false, "hosts": false,
            "contact": "Sam"}"#,
    );
    let o = h.run(&["host", "add", "box", "ssh", "box.example.invalid"]);
    let t = said(&o);
    assert!(
        !o.status.success() && t.contains("other machines. Ask Sam."),
        "{t}"
    );

    let _serve = Stop(
        h.command(&["serve", "--port", "0"])
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (url, token) = api(&h.home).await;
    let http = reqwest::Client::new();
    let get = async |path: &str| -> Value {
        let r = http.get(format!("{url}{path}")).bearer_auth(&token);
        r.send().await.unwrap().json().await.unwrap()
    };
    let post = async |path: &str, b: Value| -> (u16, String) {
        let r = http
            .post(format!("{url}{path}"))
            .bearer_auth(&token)
            .json(&b);
        let r = r.send().await.unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    };
    let m = get("/managed").await;
    assert_eq!(
        (&m["active"], &m["policy"]["cloud"]),
        (&json!(true), &json!(false))
    );
    let ids = |v: &Value| -> Vec<String> {
        let all = v.as_array().unwrap();
        all.iter()
            .map(|x| x["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(ids(&get("/providers").await["presets"]), ["ollama"]);
    assert_eq!(ids(&get("/terminals/launchers").await["agents"]), ["codex"]);
    let (_, p) = post("/projects", json!({"repo": h.repo})).await;
    let p: Value = serde_json::from_str(&p).unwrap();
    let at = format!("/projects/{}/terminals", p["id"].as_str().unwrap());
    let size = json!({"cols": 80, "rows": 24});
    let (code, t) = post(
        &at,
        json!({"agent": "claude", "size": size, "cols": 80, "rows": 24}),
    )
    .await;
    assert_eq!(code, 403, "{t}");
    assert!(
        t.contains("does not allow the agent claude. Ask Sam."),
        "{t}"
    );

    // The refusal is in the report; who and where are not.
    let mut r = String::new();
    for _ in 0..40 {
        r = get("/support").await["text"].as_str().unwrap().to_owned();
        if r.contains("the agent claude") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        r.contains("POST /api/v1/projects/{id}/terminals 403"),
        "{r}"
    );
    let id = p["id"].as_str().unwrap();
    let repo = h.repo.to_string_lossy().into_owned();
    for hidden in [
        id,
        repo.as_str(),
        "a-value-nobody-may-see",
        token.as_str(),
        "Sam\"}",
    ] {
        assert!(!r.contains(hidden), "{hidden} is in {r}");
    }

    // A change holds at once, and a broken policy stops everything but the
    // way to find out.
    std::fs::write(&h.policy, r#"{"clouds": false}"#).unwrap();
    let e = get("/projects").await;
    assert!(
        e["error"].as_str().unwrap().contains("cannot be used"),
        "{e}"
    );
    assert!(get("/managed").await["broken"].is_string());
}

#[test]
fn a_broken_policy_stops_the_program_but_not_the_report() {
    let h = Here::new("{ not json");
    let o = h.run(&["providers"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(said(&o).contains("cannot be used"), "{}", said(&o));
    let o = h.run(&["report"]);
    let t = said(&o);
    assert!(
        o.status.success() && t.starts_with("Director report"),
        "{t}"
    );
    assert!(
        t.contains("cannot be used") && !t.contains("a-value-nobody-may-see"),
        "{t}"
    );
    let o = h.run(&["report", "--out", "r.txt"]);
    assert!(o.status.success(), "{}", said(&o));
    assert!(h.repo.join("r.txt").is_file());
}
