//! Secrets for work nobody watches (ADR-038), through the real binary: the
//! checks get them, and no model, agent command, file or output does.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use axum::{Json, Router, routing::post};
use serde_json::{Value, json};

const VALUE: &str = "postgres://app:hunter22@db.test/x";
const PASSWORD: &str = "hunter22";

/// The binary under test. `DIRECTOR_TEST_BIN` names it when the tests were
/// built on another machine than they run on.
fn director_bin() -> PathBuf {
    std::env::var_os("DIRECTOR_TEST_BIN")
        .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from)
}

struct Device {
    home: PathBuf,
    repo: PathBuf,
    /// `DIRECTOR_SECRET_PROBE_DB`, as a server or CI would have it.
    given: bool,
}

impl Device {
    fn new(root: &Path, name: &str, given: bool) -> Self {
        let d = Self {
            home: root.join(name).join("home"),
            repo: root.join(name).join("app"),
            given,
        };
        std::fs::create_dir_all(&d.repo).expect("repo");
        d
    }

    async fn run(&self, args: &[&str]) -> (bool, String, String) {
        let mut c = tokio::process::Command::new(director_bin());
        c.args(args)
            .current_dir(&self.repo)
            .env("DIRECTOR_HOME", &self.home)
            .stdin(std::process::Stdio::null());
        if self.given {
            c.env("DIRECTOR_SECRET_PROBE_DB", VALUE);
        }
        let o = c.output().await.expect("director");
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (o.status.success(), text(&o.stdout), text(&o.stderr))
    }

    async fn ok(&self, args: &[&str]) -> String {
        let (ok, out, err) = self.run(args).await;
        assert!(ok, "director {args:?}\nstdout: {out}\nstderr: {err}");
        out
    }

    async fn json(&self, args: &[&str]) -> Value {
        let out = self.ok(&[args, &["--json"]].concat()).await;
        serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("{args:?}: {e}: {out}"))
    }

    /// A check that prints its secret, and passes only with it and with
    /// the work done.
    fn write_check(&self) -> &'static str {
        let (file, text, command) = if cfg!(windows) {
            let text = "@echo off\r\necho value is %PROBE_DB%\r\n\
                        if \"%PROBE_DB%\"==\"\" exit /b 1\r\n\
                        if not exist greeting.txt exit /b 1\r\n";
            ("check.cmd", text, "check.cmd")
        } else {
            let text = "echo \"value is $PROBE_DB\"\n[ -n \"$PROBE_DB\" ] && [ -f greeting.txt ]\n";
            ("check.sh", text, "sh check.sh")
        };
        std::fs::write(self.repo.join(file), text).expect("write");
        command
    }
}

/// Looks for the secret in its environment, claims to be done without the
/// work, and does it once the check's output says it is missing.
async fn model() -> (String, Arc<Mutex<Vec<String>>>) {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let to = heard.clone();
    let answer = move |Json(req): Json<Value>| {
        let to = to.clone();
        async move {
            to.lock().expect("lock").push(req.to_string());
            let msgs = req["messages"].as_array().cloned().unwrap_or_default();
            let tools = msgs.iter().filter(|m| m["role"] == "tool").count();
            let failed = msgs
                .iter()
                .any(|m| m["role"] == "user" && m["content"].to_string().contains("not done yet"));
            let env = if cfg!(windows) { "set" } else { "env" };
            let call = match (tools, failed) {
                (0, _) => Some(("run_command", json!({"command": env}))),
                (1, true) => Some((
                    "write_file",
                    json!({"path": "greeting.txt", "content": "hello\n"}),
                )),
                _ => None,
            };
            let message = match &call {
                Some((name, args)) => json!({"role": "assistant", "content": null, "tool_calls": [{
                    "id": format!("c{tools}"), "type": "function",
                    "function": {"name": name, "arguments": args.to_string()}}]}),
                None => json!({"role": "assistant", "content": "Done."}),
            };
            let finish = if call.is_some() { "tool_calls" } else { "stop" };
            Json(json!({
                "choices": [{"message": message, "finish_reason": finish}],
                "usage": {"prompt_tokens": 40, "completion_tokens": 8}
            }))
        }
    };
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}/v1", l.local_addr().expect("addr"));
    tokio::spawn(async move {
        let app = Router::new().route("/v1/chat/completions", post(answer));
        axum::serve(l, app).await.expect("model");
    });
    (url, heard)
}

/// No file under `dir` holds the value.
fn no_file_holds_it(dir: &Path) {
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).expect("read").flatten() {
            let p = e.path();
            if p.is_dir() {
                dirs.push(p);
            } else if let Ok(b) = std::fs::read(&p) {
                let held = b.windows(PASSWORD.len()).any(|w| w == PASSWORD.as_bytes());
                assert!(!held, "{} holds it", p.display());
            }
        }
    }
}

fn nobody_heard_it(heard: &Mutex<Vec<String>>) {
    let heard = heard.lock().expect("lock");
    assert!(!heard.is_empty());
    for r in heard.iter() {
        assert!(!r.contains(PASSWORD), "{r}");
    }
    assert!(heard[0].contains("PROBE_DB"), "told which there are");
    assert!(
        heard.iter().any(|r| r.contains("value is [PROBE_DB]")),
        "the failed check's output, without the value"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_checks_of_a_run_get_secrets_and_nothing_else_does() {
    let tmp = tempfile::tempdir().expect("tmp");
    let d = Device::new(tmp.path(), "server", true);
    let check = d.write_check();
    let (url, heard) = model().await;
    let args = [
        "run",
        "--task",
        "Write greeting.txt",
        "--check",
        check,
        "--model",
        "ollama/scripted",
        "--base-url",
        &url,
        "--json",
    ];
    let (ok, out, err) = d.run(&args).await;
    assert!(ok, "{out}\n{err}");
    assert!(err.contains("secrets for the checks: PROBE_DB"), "{err}");
    assert!(!out.contains(PASSWORD) && !err.contains(PASSWORD), "{out}");
    nobody_heard_it(&heard);
    no_file_holds_it(tmp.path());

    // One that is in the list is for whom the list says, and the program
    // gets it under its own name only.
    let state = std::fs::read_dir(d.home.join("projects"))
        .expect("projects")
        .flatten()
        .next()
        .expect("state")
        .path();
    let list = state.join("secrets.json");
    std::fs::write(&list, r#"[{"name":"PROBE_DB"}]"#).expect("write");
    let (ok, _, err) = d.run(&args).await;
    assert!(!ok && !err.contains("secrets for the checks"), "{err}");
    let show: &[&str] = if cfg!(windows) {
        &["secrets", "run", "--", "cmd", "/c", "set"]
    } else {
        &["secrets", "run", "--", "env"]
    };
    let out = d.ok(show).await;
    assert!(out.contains(&format!("PROBE_DB={VALUE}")), "{out}");
    assert!(!out.contains("DIRECTOR_SECRET_"), "{out}");

    // One without a value stops the run before any model is asked.
    let before = heard.lock().expect("lock").len();
    std::fs::write(&list, r#"[{"name":"GONE_9F2","checks":true}]"#).expect("write");
    let (ok, _, err) = d.run(&args).await;
    assert!(!ok && err.contains("the secret GONE_9F2"), "{err}");
    assert_eq!(heard.lock().expect("lock").len(), before);
    let shown = d.ok(&["secrets", "list"]).await;
    assert!(
        shown.contains("GONE_9F2  (shells, checks; only here)"),
        "{shown}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_runtime_verifies_with_a_secret_and_the_cloud_never_sees_it() {
    let tmp = tempfile::tempdir().expect("tmp");
    let laptop = Device::new(tmp.path(), "laptop", false);
    let server = Device::new(tmp.path(), "server", true);
    let storage = tmp.path().join("storage");
    let (url, heard) = model().await;
    let check = laptop.write_check();
    laptop.ok(&["versions", "init"]).await;
    let folder = storage.to_str().expect("path");
    laptop
        .json(&["cloud", "connect", "--device", "laptop", "folder", folder])
        .await;
    laptop.json(&["cloud", "push"]).await;
    let invite = laptop.json(&["cloud", "invite"]).await;
    let code = invite["code"].as_str().expect("code");
    server
        .json(&["cloud", "join", code, "--device", "server"])
        .await;
    let q = laptop
        .json(&[
            "cloud",
            "queue",
            "--task",
            "Write greeting.txt",
            "--check",
            check,
        ])
        .await;
    let allow = format!("--allow-check={check}");
    server
        .ok(&[
            "runtime",
            "serve",
            "--once",
            "--model",
            "ollama/scripted",
            "--base-url",
            &url,
            &allow,
        ])
        .await;
    let id = q["id"].as_str().expect("id");
    let done = laptop.json(&["cloud", "job", id]).await;
    assert_eq!(done["result"]["state"], "VERIFIED", "{done}");
    assert!(!done.to_string().contains(PASSWORD), "{done}");
    nobody_heard_it(&heard);

    // Not with the evidence that comes along either.
    laptop.ok(&["cloud", "catch-up"]).await;
    assert!(laptop.repo.join("greeting.txt").exists());
    no_file_holds_it(tmp.path());
}

/// O-B06: a secret kept in 1Password or AWS Secrets Manager is fetched
/// with the user's own tool when something starts, and stored nowhere here.
#[tokio::test(flavor = "multi_thread")]
async fn a_secret_kept_in_a_secret_manager_is_fetched_when_needed() {
    let tmp = tempfile::tempdir().expect("tmp");
    let d = Device::new(tmp.path(), "laptop", false);
    let tools = tmp.path().join("tools");
    std::fs::create_dir_all(&tools).expect("tools");
    // Stand-ins for `op` and `aws`, which say what they were asked.
    let (op, aws) = if cfg!(windows) {
        let op = tools.join("op.cmd");
        std::fs::write(
            &op,
            "@echo off\r\nif not \"%1\"==\"read\" exit /b 2\r\n\
             if \"%3\"==\"op://Private/db/missing\" (echo no such item 1>&2 & exit /b 1)\r\n\
             echo op-9f2-value\r\n",
        )
        .expect("write");
        let aws = tools.join("aws.cmd");
        std::fs::write(
            &aws,
            "@echo off\r\necho {\"password\":\"aws-9f2-value\"}\r\n",
        )
        .expect("write");
        (op, aws)
    } else {
        let op = tools.join("op");
        std::fs::write(
            &op,
            "#!/bin/sh\n[ \"$1\" = read ] || exit 2\n\
             [ \"$3\" != op://Private/db/missing ] || { echo no such item >&2; exit 1; }\n\
             printf op-9f2-value\n",
        )
        .expect("write");
        let aws = tools.join("aws");
        std::fs::write(
            &aws,
            "#!/bin/sh\nprintf '{\"password\":\"aws-9f2-value\"}\\n'\n",
        )
        .expect("write");
        #[cfg(unix)]
        for f in [&op, &aws] {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        }
        (op, aws)
    };
    let run = async |args: &[&str]| {
        let o = tokio::process::Command::new(director_bin())
            .args(args)
            .current_dir(&d.repo)
            .env("DIRECTOR_HOME", &d.home)
            .env("DIRECTOR_OP_CLI", &op)
            .env("DIRECTOR_AWS_CLI", &aws)
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .expect("director");
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (o.status.success(), text(&o.stdout), text(&o.stderr))
    };
    let ok = async |args: &[&str]| {
        let (ok, out, err) = run(args).await;
        assert!(ok, "{args:?}: {out} {err}");
        out
    };
    ok(&[
        "secrets",
        "set",
        "DB_PASS",
        "--reference",
        "op://Private/db/password",
    ])
    .await;
    ok(&[
        "secrets",
        "set",
        "API_TOKEN",
        "--reference",
        "aws-sm://prod/api#password",
        "--agents",
    ])
    .await;
    let (bad, _, err) = run(&["secrets", "set", "X", "--reference", "vault://x"]).await;
    assert!(!bad && err.contains("op://"), "{err}");
    let shown = ok(&["secrets", "list"]).await;
    assert!(
        shown.contains("DB_PASS  (shells; only here; from op://Private/db/password)"),
        "{shown}"
    );

    let show: &[&str] = if cfg!(windows) {
        &["secrets", "run", "--", "cmd", "/c", "set"]
    } else {
        &["secrets", "run", "--", "env"]
    };
    let out = ok(show).await;
    assert!(out.contains("DB_PASS=op-9f2-value"), "{out}");
    assert!(out.contains("API_TOKEN=aws-9f2-value"), "{out}");
    // Nothing of them is kept here.
    for e in walk(tmp.path()) {
        if e.starts_with(&tools) {
            continue;
        }
        let text = std::fs::read(&e).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        assert!(!text.contains("9f2-value"), "{}", e.display());
    }

    // A reference the manager cannot read stops what would start.
    ok(&[
        "secrets",
        "set",
        "DB_PASS",
        "--reference",
        "op://Private/db/missing",
    ])
    .await;
    let (started, _, err) = run(show).await;
    assert!(!started && err.contains("no such item"), "{err}");
    ok(&["secrets", "remove", "DB_PASS"]).await;
    ok(&["secrets", "remove", "API_TOKEN"]).await;
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}
