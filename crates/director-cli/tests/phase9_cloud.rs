//! §150 laptop-off continuation and §151 manual-only sync, through the real
//! `director` binary: a laptop starts work and pushes it to storage the user
//! owns; with the laptop off, a phone queues a task that a headless runtime
//! runs; the laptop catches up with the files, tasks and evidence, then
//! carries on locally once the runtime has stopped.
//!
//! Each device has its own Director home, so nothing is shared but the
//! storage folder. No keychain is touched: folder storage needs no secret.

use std::path::{Path, PathBuf};

use axum::{Json, routing::post};
use serde_json::{Value, json};

/// A model that writes one file named after the task, then reports: a task
/// that mentions "remote" gets remote.txt, "later" later.txt, any other
/// greeting.txt.
async fn scripted(Json(req): Json<Value>) -> Json<Value> {
    let msgs = req["messages"].as_array().cloned().unwrap_or_default();
    let wrote = msgs.iter().any(|m| m["role"] == "tool");
    let asked = |word: &str| {
        msgs.iter()
            .filter(|m| m["role"] == "user")
            .any(|m| m["content"].to_string().contains(word))
    };
    let file = if asked("remote") {
        "remote.txt"
    } else if asked("later") {
        "later.txt"
    } else {
        "greeting.txt"
    };
    let message = if wrote {
        json!({"role": "assistant", "content": format!("Created {file}.")})
    } else {
        let args = json!({"path": file, "content": "hello\n"}).to_string();
        json!({"role": "assistant", "content": null, "tool_calls": [{
            "id": "call_1", "type": "function",
            "function": {"name": "write_file", "arguments": args}}]})
    };
    let finish = if wrote { "stop" } else { "tool_calls" };
    Json(json!({
        "choices": [{"message": message, "finish_reason": finish}],
        "usage": {"prompt_tokens": 40, "completion_tokens": 8}
    }))
}

/// The binary under test. `DIRECTOR_TEST_BIN` names it when the tests were
/// built on another machine than they run on.
fn director_bin() -> PathBuf {
    std::env::var_os("DIRECTOR_TEST_BIN")
        .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from)
}

/// One machine: its own Director home and project folder.
struct Device {
    home: PathBuf,
    repo: PathBuf,
}

impl Device {
    fn new(root: &Path, name: &str) -> Self {
        let d = Self {
            home: root.join(name).join("home"),
            repo: root.join(name).join("repo"),
        };
        std::fs::create_dir_all(&d.repo).expect("repo");
        d
    }

    async fn director(&self, args: &[&str]) -> (bool, String, String) {
        let out = tokio::process::Command::new(director_bin())
            .args(args)
            .arg("--repo")
            .arg(&self.repo)
            .env("DIRECTOR_HOME", &self.home)
            .env_remove("DIRECTOR_RELAY_TOKEN")
            .output()
            .await
            .expect("director");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    async fn ok(&self, args: &[&str]) -> String {
        let (ok, out, err) = self.director(args).await;
        assert!(ok, "director {args:?} failed\nstdout: {out}\nstderr: {err}");
        out
    }

    async fn json(&self, args: &[&str]) -> Value {
        let mut a = args.to_vec();
        a.push("--json");
        let out = self.ok(&a).await;
        serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("{args:?}: {e}: {out}"))
    }

    fn read(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.repo.join(rel)).ok()
    }
}

/// Files under the storage folder, so a test can tell nothing was uploaded.
fn stored(dir: &Path) -> usize {
    fn walk(d: &Path, n: &mut usize) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, n);
            } else {
                *n += 1;
            }
        }
    }
    let mut n = 0;
    walk(dir, &mut n);
    n
}

/// Whether any stored file holds `needle` as plain bytes.
fn contains(dir: &Path, needle: &[u8]) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            let p = e.path();
            if p.is_dir() {
                contains(&p, needle)
            } else {
                std::fs::read(&p).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle))
            }
        })
}

#[tokio::test(flavor = "multi_thread")]
async fn s150_work_continues_while_the_laptop_is_off() {
    let tmp = tempfile::tempdir().expect("tmp");
    let storage = tmp.path().join("storage");
    let laptop = Device::new(tmp.path(), "laptop");
    let server = Device::new(tmp.path(), "server");
    let phone = Device::new(tmp.path(), "phone");

    let model = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}/v1", model.local_addr().expect("addr"));
    tokio::spawn(async move {
        let app = axum::Router::new().route("/v1/chat/completions", post(scripted));
        axum::serve(model, app).await.expect("model");
    });
    let check = if cfg!(windows) {
        "type remote.txt"
    } else {
        "cat remote.txt"
    };
    let greet = if cfg!(windows) {
        "type greeting.txt"
    } else {
        "cat greeting.txt"
    };

    // 1. Start locally: a project with history, connected to a storage
    // folder, and a task run on the laptop.
    std::fs::write(laptop.repo.join("notes.md"), "# Notes\n").expect("write");
    laptop.ok(&["versions", "init"]).await;
    let connected = laptop
        .json(&[
            "cloud",
            "connect",
            "--device",
            "laptop",
            "folder",
            storage.to_str().expect("path"),
        ])
        .await;
    assert_eq!(connected["sync"], "manual");
    assert!(connected["cloud_version"].is_null());
    let (ok, out, err) = laptop
        .director(&[
            "run",
            "--task",
            "Create greeting.txt containing hello",
            "--model",
            "ollama/scripted",
            "--base-url",
            &url,
            "--check",
            greet,
        ])
        .await;
    assert!(ok, "local run failed\n{out}\n{err}");
    assert_eq!(laptop.read("greeting.txt").as_deref(), Some("hello\n"));

    // §151: work and closing do not upload; only a push does.
    std::fs::write(laptop.repo.join("notes.md"), "# Notes\nlocal edit\n").expect("write");
    assert_eq!(stored(&storage), 0, "nothing may be uploaded before a push");
    let status = laptop.json(&["cloud", "status"]).await;
    assert_eq!(status["relation"], "cloud empty");

    // 2. Push to Cloud.
    let pushed = laptop.json(&["cloud", "push"]).await;
    assert!(pushed["uploaded"].as_u64() > Some(0), "{pushed}");
    let pushed_version = pushed["version"].as_str().expect("version").to_owned();
    assert!(stored(&storage) > 0);
    // Nothing on disk is readable: values are sealed before they leave.
    assert!(
        !contains(&storage, b"local edit"),
        "plaintext reached storage"
    );
    let invite = laptop.json(&["cloud", "invite"]).await;
    let code = invite["code"].as_str().expect("code").to_owned();

    // 3. The laptop is off from here on. A server and a phone join.
    let joined = server
        .json(&["cloud", "join", &code, "--device", "server"])
        .await;
    assert_eq!(
        joined["catch_up"]["cloud_version"].as_str(),
        Some(pushed_version.as_str())
    );
    assert_eq!(server.read("greeting.txt").as_deref(), Some("hello\n"));
    assert_eq!(
        server.read("notes.md").as_deref(),
        Some("# Notes\nlocal edit\n")
    );
    phone
        .json(&["cloud", "join", &code, "--device", "phone"])
        .await;

    // 4. The phone asks remote compute for work.
    let queued = phone
        .json(&[
            "cloud",
            "queue",
            "--task",
            "Create remote.txt containing hello",
            "--check",
            check,
        ])
        .await;
    let job = queued["id"].as_str().expect("id").to_owned();
    // A job whose check the runtime was not started with is refused.
    let refused = phone
        .json(&[
            "cloud",
            "queue",
            "--task",
            "Delete everything",
            "--check",
            "rm -rf /",
        ])
        .await;
    let refused = refused["id"].as_str().expect("id").to_owned();

    // 5. The runtime runs what is queued, then stops.
    let out = server
        .ok(&[
            "runtime",
            "serve",
            "--once",
            "--holder",
            "box",
            "--model",
            "ollama/scripted",
            "--base-url",
            &url,
            "--allow-check",
            check,
            "--max-jobs-per-day",
            "5",
        ])
        .await;
    assert!(out.is_empty() || !out.contains("error"), "{out}");
    let done = phone.json(&["cloud", "job", &job]).await;
    assert_eq!(done["result"]["state"], "VERIFIED", "{done}");
    assert_eq!(done["result"]["holder"], "box");
    let cloud_version = done["result"]["version"]
        .as_str()
        .expect("the job's work is a cloud version")
        .to_owned();
    let no = phone.json(&["cloud", "job", &refused]).await;
    assert_eq!(no["result"]["state"], "REFUSED", "{no}");
    assert!(server.read("remote.txt").is_some());
    let status = phone.json(&["cloud", "status"]).await;
    assert_eq!(
        status["cloud_version"].as_str(),
        Some(cloud_version.as_str())
    );
    let runtimes = status["runtimes"].as_array().expect("runtimes");
    assert!(
        runtimes
            .iter()
            .any(|r| r["holder"] == "box" && r["state"] == "stopped" && r["jobs_today"] == 1),
        "{status}"
    );

    // 6. The laptop comes back and catches up into its original folder.
    let behind = laptop.json(&["cloud", "status"]).await;
    assert_eq!(behind["relation"], "behind", "{behind}");
    let caught = laptop.json(&["cloud", "catch-up"]).await;
    assert!(caught["fetched"].as_u64() > Some(0), "{caught}");
    assert_eq!(laptop.read("remote.txt").as_deref(), Some("hello\n"));
    assert_eq!(laptop.read("greeting.txt").as_deref(), Some("hello\n"));
    // The remote task, its run and its evidence are in the laptop's journal.
    assert!(
        caught["state"]["events_added"].as_u64() > Some(0),
        "{caught}"
    );
    let head = laptop.json(&["versions", "show", "HEAD"]).await;
    assert!(head["version"]["state"].is_string(), "{head}");
    let log = laptop.json(&["versions", "log"]).await;
    let text = log.to_string();
    assert!(text.contains(&cloud_version[..12]), "{log}");

    // 7. Remote compute is stopped; work continues locally and pushes.
    let later = if cfg!(windows) {
        "type later.txt"
    } else {
        "cat later.txt"
    };
    let (ok, out, err) = laptop
        .director(&[
            "run",
            "--task",
            "Create later.txt containing hello",
            "--model",
            "ollama/scripted",
            "--base-url",
            &url,
            "--check",
            later,
        ])
        .await;
    assert!(ok, "local run after catch-up failed\n{out}\n{err}");
    std::fs::write(laptop.repo.join("notes.md"), "# Notes\nback home\n").expect("write");
    let again = laptop.json(&["cloud", "push"]).await;
    assert!(!again["up_to_date"].as_bool().unwrap_or(true), "{again}");
    let synced = laptop.json(&["cloud", "status"]).await;
    assert_eq!(synced["relation"], "in sync", "{synced}");
}

/// §154 with real processes: two runtimes look at the same queue at the
/// same moment, and every job runs exactly once.
#[tokio::test(flavor = "multi_thread")]
async fn s154_two_runtimes_never_run_the_same_job() {
    let tmp = tempfile::tempdir().expect("tmp");
    let storage = tmp.path().join("storage");
    let laptop = Device::new(tmp.path(), "laptop");
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let model = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}/v1", model.local_addr().expect("addr"));
    let seen = calls.clone();
    tokio::spawn(async move {
        let app = axum::Router::new().route(
            "/v1/chat/completions",
            post(move |Json(req): Json<Value>| async move {
                let msgs = req["messages"].as_array().cloned().unwrap_or_default();
                if !msgs.iter().any(|m| m["role"] == "tool") {
                    // One first request for each run.
                    seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                }
                scripted(Json(req)).await
            }),
        );
        axum::serve(model, app).await.expect("model");
    });
    std::fs::write(laptop.repo.join("notes.md"), "# Notes\n").expect("write");
    laptop.ok(&["versions", "init"]).await;
    laptop
        .json(&[
            "cloud",
            "connect",
            "--device",
            "laptop",
            "folder",
            storage.to_str().expect("path"),
        ])
        .await;
    laptop.json(&["cloud", "push"]).await;
    let code = laptop.json(&["cloud", "invite"]).await["code"]
        .as_str()
        .expect("code")
        .to_owned();
    let (one, two) = (
        Device::new(tmp.path(), "one"),
        Device::new(tmp.path(), "two"),
    );
    for (d, name) in [(&one, "one"), (&two, "two")] {
        d.json(&["cloud", "join", &code, "--device", name]).await;
    }
    let mut ids = Vec::new();
    for task in ["Create remote.txt", "Create later.txt"] {
        let q = laptop.json(&["cloud", "queue", "--task", task]).await;
        ids.push(q["id"].as_str().expect("id").to_owned());
    }
    let serve = |holder: &'static str| {
        [
            "runtime",
            "serve",
            "--once",
            "--holder",
            holder,
            "--model",
            "ollama/scripted",
            "--base-url",
        ]
    };
    let (mut a, mut b) = (serve("one").to_vec(), serve("two").to_vec());
    a.push(&url);
    b.push(&url);
    let (ra, rb) = tokio::join!(one.director(&a), two.director(&b));
    assert!(ra.0 && rb.0, "{ra:?}\n{rb:?}");
    let logs = format!("{}\n{}", ra.2, rb.2);
    for id in &ids {
        let j = laptop.json(&["cloud", "job", id]).await;
        assert!(j["result"]["version"].is_string(), "{j}\n{logs}");
    }
    // One run for each job: when both finish at once, the second result is
    // merged with the first, not thrown away and paid for again.
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), ids.len());
    laptop.json(&["cloud", "catch-up"]).await;
    assert_eq!(laptop.read("remote.txt").as_deref(), Some("hello\n"));
    assert_eq!(laptop.read("later.txt").as_deref(), Some("hello\n"));
}

/// The last verified version and how pushing it went, as noted on disk.
fn verified(home: &Path) -> Option<Value> {
    std::fs::read_dir(home.join("projects"))
        .ok()?
        .flatten()
        .find_map(|e| std::fs::read(e.path().join("cloud").join("verified.json")).ok())
        .map(|b| serde_json::from_slice(&b).expect("verified.json"))
}

/// §72 after successful verification, and §151 before it is chosen: what
/// verified is pushed, what changed since is not, and work that did not
/// verify, or must not leave, stays.
#[tokio::test(flavor = "multi_thread")]
async fn s72_verified_work_is_pushed_and_nothing_since() {
    let tmp = tempfile::tempdir().expect("tmp");
    let storage = tmp.path().join("storage");
    let laptop = Device::new(tmp.path(), "laptop");
    let model = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}/v1", model.local_addr().expect("addr"));
    tokio::spawn(async move {
        let app = axum::Router::new().route("/v1/chat/completions", post(scripted));
        axum::serve(model, app).await.expect("model");
    });
    let run = |task: &'static str, check: &'static str, more: &'static [&'static str]| {
        let (laptop, url) = (&laptop, url.as_str());
        async move {
            // A check that already passes would prove nothing.
            let _ = std::fs::remove_file(laptop.repo.join(check));
            let check = format!("{} {check}", if cfg!(windows) { "type" } else { "cat" });
            let mut a = vec!["run", "--task", task, "--model", "ollama/scripted"];
            a.extend(["--base-url", url, "--max-repairs", "0", "--check", &check]);
            a.extend(more);
            laptop.director(&a).await
        }
    };
    let cloud_version = || async {
        let s = laptop.json(&["cloud", "status"]).await;
        s["cloud_version"].as_str().map(str::to_owned)
    };
    let edit = |text: &str| std::fs::write(laptop.repo.join("notes.md"), text).expect("write");

    edit("one\n");
    laptop.ok(&["versions", "init"]).await;
    let folder = storage.to_str().expect("path");
    laptop
        .json(&["cloud", "connect", "--device", "laptop", "folder", folder])
        .await;

    // Manual: verified work stays here, and so it does when the choice
    // changes afterwards. It is sent when asked for.
    let (ok, _, err) = run("Create greeting.txt", "greeting.txt", &[]).await;
    assert!(ok, "{err}");
    let set = laptop.json(&["cloud", "sync", "verified"]).await;
    assert_eq!(set["sync"], "verified");
    assert_eq!(stored(&storage), 0, "nothing was to be uploaded");
    let first = verified(&laptop.home).expect("noted");
    assert_eq!(first["automatic"], false, "{first}");
    edit("two\n");
    let pushed = laptop.json(&["cloud", "push", "--verified"]).await;
    assert_eq!(pushed["version"], first["version"], "{pushed}");
    let status = laptop.json(&["cloud", "status"]).await;
    assert_eq!(
        status["unsaved_changes"], 1,
        "the edit is not in it: {status}"
    );

    // A run that verifies is pushed by itself.
    let (ok, _, err) = run("Create remote.txt", "remote.txt", &["--json"]).await;
    assert!(ok && err.contains("pushed the verified version"), "{err}");
    let second = verified(&laptop.home).expect("noted");
    assert_eq!(cloud_version().await.as_deref(), second["version"].as_str());
    assert_eq!(second["tried"]["ok"], true, "{second}");
    assert_ne!(first["version"], second["version"]);

    // Edits since, work that fails its check, and a run told not to: none
    // of them reach the cloud. Asking again finds it there.
    edit("three, unchecked\n");
    let (ok, _, _) = run("Create greeting.txt", "missing.txt", &[]).await;
    assert!(!ok, "its check cannot pass");
    let again = laptop.json(&["cloud", "push", "--verified"]).await;
    assert_eq!(again["up_to_date"], true, "{again}");
    let (ok, _, err) = run("Create later.txt", "later.txt", &["--no-sync"]).await;
    assert!(ok, "{err}");
    assert_eq!(cloud_version().await.as_deref(), second["version"].as_str());
    let code = laptop.json(&["cloud", "invite"]).await["code"]
        .as_str()
        .expect("code")
        .to_owned();
    let phone = Device::new(tmp.path(), "phone");
    phone
        .json(&["cloud", "join", &code, "--device", "phone"])
        .await;
    assert_eq!(phone.read("notes.md").as_deref(), Some("two\n"));
    assert_eq!(phone.read("remote.txt").as_deref(), Some("hello\n"));
    assert_eq!(phone.read("later.txt"), None);

    // Storage that is away does not fail the work, and the version that
    // verified is the one sent later, not the folder as it is by then.
    let away = tmp.path().join("unplugged");
    std::fs::rename(&storage, &away).expect("unplug");
    std::fs::write(&storage, "not a folder").expect("write");
    let (ok, _, err) = run("Create later.txt", "later.txt", &[]).await;
    assert!(ok && err.contains("was not pushed"), "{err}");
    let third = verified(&laptop.home).expect("noted");
    assert_eq!(third["tried"]["ok"], false, "{third}");
    assert_eq!(third["automatic"], true, "{third}");
    std::fs::remove_file(&storage).expect("remove");
    std::fs::rename(&away, &storage).expect("plug in");
    edit("four, unchecked\n");
    laptop.json(&["cloud", "push", "--verified"]).await;
    assert_eq!(cloud_version().await.as_deref(), third["version"].as_str());
    phone.json(&["cloud", "catch-up"]).await;
    assert_eq!(
        phone.read("notes.md").as_deref(),
        Some("three, unchecked\n")
    );

    // A push by hand puts a newer version there; the verified one is in it.
    laptop.json(&["cloud", "push"]).await;
    let by_hand = cloud_version().await;
    let again = laptop.json(&["cloud", "push", "--verified"]).await;
    assert_eq!(again["up_to_date"], true, "{again}");
    assert_eq!(cloud_version().await, by_hand);

    // A secret stops it, by name, until the user allows that file.
    std::fs::write(laptop.repo.join(".env"), "KEY=1\n").expect("write");
    let (ok, _, err) = run("Create greeting.txt", "greeting.txt", &[]).await;
    assert!(
        ok && err.contains("was not pushed") && err.contains(".env"),
        "{err}"
    );
    assert_eq!(cloud_version().await, by_hand);
    laptop
        .json(&["cloud", "push", "--verified", "--allow-secret", ".env"])
        .await;
    assert_ne!(cloud_version().await, by_hand);

    // Back to manual, nothing more goes; leaving the cloud forgets it all.
    laptop.json(&["cloud", "sync", "manual"]).await;
    let before = cloud_version().await;
    edit("five\n");
    let (ok, _, err) = run("Create later.txt", "later.txt", &[]).await;
    assert!(ok, "{err}");
    assert_eq!(cloud_version().await, before);
    laptop.json(&["cloud", "disconnect"]).await;
    assert!(verified(&laptop.home).is_none());
}

/// §72 after agent completion, after significant changes, and before an
/// authorized handoff: each sends what it should and nothing it should not.
#[tokio::test(flavor = "multi_thread")]
async fn s72_agent_work_significant_changes_and_handoff() {
    let tmp = tempfile::tempdir().expect("tmp");
    let storage = tmp.path().join("storage");
    let laptop = Device::new(tmp.path(), "laptop");
    let model = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}/v1", model.local_addr().expect("addr"));
    tokio::spawn(async move {
        let app = axum::Router::new().route("/v1/chat/completions", post(scripted));
        axum::serve(model, app).await.expect("model");
    });
    let run = |task: &'static str, check: &'static str, more: &'static [&'static str]| {
        let (laptop, url) = (&laptop, url.as_str());
        async move {
            let _ = std::fs::remove_file(laptop.repo.join(check));
            let check = format!("{} {check}", if cfg!(windows) { "type" } else { "cat" });
            let mut a = vec!["run", "--task", task, "--model", "ollama/scripted"];
            a.extend(["--base-url", url, "--max-repairs", "0", "--check", &check]);
            a.extend(more);
            laptop.director(&a).await
        }
    };
    let cloud_version = || async {
        let s = laptop.json(&["cloud", "status"]).await;
        s["cloud_version"].as_str().map(str::to_owned)
    };
    let write = |name: &str, text: &str| {
        std::fs::write(laptop.repo.join(name), text).expect("write");
    };
    // As if written a while ago.
    let settle = |name: &str| {
        let f = std::fs::File::options()
            .write(true)
            .open(laptop.repo.join(name))
            .expect("open");
        let then = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
        f.set_modified(then).expect("set time");
    };

    write("notes.md", "one\n");
    laptop.ok(&["versions", "init"]).await;
    let folder = storage.to_str().expect("path");
    laptop
        .json(&["cloud", "connect", "--device", "laptop", "folder", folder])
        .await;

    // When an agent finishes: work that failed its check goes too; a run
    // told not to does not.
    let set = laptop.json(&["cloud", "sync", "done"]).await;
    assert_eq!(set["sync"], "done");
    let (ok, _, err) = run("Create greeting.txt", "missing.txt", &[]).await;
    assert!(
        !ok && err.contains("pushed the version the agent left"),
        "{err}"
    );
    let left = verified(&laptop.home).expect("noted");
    assert_eq!(left["verified"], false, "{left}");
    assert_eq!(cloud_version().await.as_deref(), left["version"].as_str());
    let (ok, _, err) = run("Create later.txt", "later.txt", &["--no-sync"]).await;
    assert!(ok, "{err}");
    assert_eq!(cloud_version().await.as_deref(), left["version"].as_str());
    let again = laptop.json(&["cloud", "push", "--verified"]).await;
    assert_eq!(again["up_to_date"], true, "{again}");

    // After verified work only, the work that did not verify is not noted
    // for sending.
    laptop.json(&["cloud", "sync", "verified"]).await;
    let (ok, _, _) = run("Create greeting.txt", "missing.txt", &[]).await;
    assert!(!ok);
    assert_eq!(
        verified(&laptop.home).expect("noted")["version"],
        left["version"]
    );
    let (ok, _, err) = laptop.director(&["cloud", "push", "--verified"]).await;
    assert!(!ok && err.contains("did not verify"), "{err}");

    // Significant changes: enough files, and none changing still.
    let set = laptop
        .json(&[
            "cloud",
            "sync",
            "changes",
            "--files",
            "3",
            "--quiet-minutes",
            "1",
        ])
        .await;
    assert_eq!(set["changes"]["files"], 3, "{set}");
    laptop.json(&["cloud", "push"]).await;
    let before = cloud_version().await;
    write("a.txt", "a\n");
    settle("a.txt");
    let not = laptop.json(&["cloud", "push", "--significant"]).await;
    assert_eq!(not["pushed"], false, "{not}");
    assert!(
        not["why"]
            .as_str()
            .is_some_and(|w| w.contains("waits for 3")),
        "{not}"
    );
    write("b.txt", "b\n");
    write("c.txt", "c\n");
    let busy = laptop.json(&["cloud", "push", "--significant"]).await;
    assert!(
        busy["why"]
            .as_str()
            .is_some_and(|w| w.contains("last 1 minute")),
        "{busy}"
    );
    assert_eq!(cloud_version().await, before);
    settle("b.txt");
    settle("c.txt");
    let went = laptop.json(&["cloud", "push", "--significant"]).await;
    assert!(went["version"].is_string(), "{went}");
    assert_ne!(cloud_version().await, before);

    // Handing work to remote compute: told what it starts from, and with
    // the setting or --push, this copy's work goes first.
    laptop.json(&["cloud", "sync", "manual"]).await;
    write("handoff.txt", "for the runtime\n");
    let before = cloud_version().await;
    let (ok, out, err) = laptop
        .director(&["cloud", "queue", "--task", "Use handoff.txt", "--json"])
        .await;
    assert!(
        ok && err.contains("has work the cloud does not"),
        "{out} {err}"
    );
    assert_eq!(cloud_version().await, before, "manual stays manual");
    let set = laptop.json(&["cloud", "handoff", "push"]).await;
    assert_eq!(set["push_before_handoff"], true);
    let q = laptop
        .json(&["cloud", "queue", "--task", "Use handoff.txt"])
        .await;
    assert!(q["pushed"]["version"].is_string(), "{q}");
    assert_eq!(
        cloud_version().await.as_deref(),
        q["pushed"]["version"].as_str()
    );
    write("handoff.txt", "changed again\n");
    let q = laptop
        .json(&["cloud", "queue", "--task", "Again", "--as-is"])
        .await;
    assert!(q["pushed"].is_null(), "{q}");
}

/// §69 a runtime's daily spending limit: it needs a price to be measured,
/// is refused without one, and holds back the job after the one that
/// reached it.
#[tokio::test(flavor = "multi_thread")]
async fn s69_a_daily_limit_is_measured_or_refused() {
    let tmp = tempfile::tempdir().expect("tmp");
    let storage = tmp.path().join("storage");
    let laptop = Device::new(tmp.path(), "laptop");
    let server = Device::new(tmp.path(), "server");
    let model = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}/v1", model.local_addr().expect("addr"));
    tokio::spawn(async move {
        let app = axum::Router::new().route("/v1/chat/completions", post(scripted));
        axum::serve(model, app).await.expect("model");
    });
    std::fs::write(laptop.repo.join("notes.md"), "# Notes\n").expect("write");
    laptop.ok(&["versions", "init"]).await;
    let folder = storage.to_str().expect("path");
    laptop
        .json(&["cloud", "connect", "--device", "laptop", "folder", folder])
        .await;
    laptop.json(&["cloud", "push"]).await;
    let code = laptop.json(&["cloud", "invite"]).await["code"]
        .as_str()
        .expect("code")
        .to_owned();
    server
        .json(&["cloud", "join", &code, "--device", "server"])
        .await;
    let queue = async |task: &str, more: &[&str]| {
        let a = [&["cloud", "queue", "--task", task][..], more].concat();
        let q = laptop.json(&a).await;
        q["id"].as_str().expect("id").to_owned()
    };
    let first = queue("Create remote.txt", &[]).await;
    let second = queue("Create later.txt", &[]).await;

    let mut serve = vec!["runtime", "serve", "--once", "--model", "ollama/scripted"];
    serve.extend(["--base-url", &url, "--max-usd-per-day", "50"]);
    let (ok, _, err) = server.director(&serve).await;
    assert!(
        !ok && err.contains("needs the price of ollama/scripted"),
        "{err}"
    );
    let (ok, _, err) = laptop
        .director(&[
            "host",
            "deploy",
            "box",
            "--model",
            "ollama/scripted",
            "--max-usd-per-day",
            "50",
        ])
        .await;
    assert!(
        !ok && err.contains("needs the price of ollama/scripted"),
        "{err}"
    );

    // At a dollar a token, two calls of 48 tokens cost 96: over the limit.
    serve.extend(["--price-in", "1000000", "--price-out", "1000000"]);
    server.ok(&serve).await;
    let done = laptop.json(&["cloud", "job", &first]).await;
    assert_eq!(done["result"]["cost_usd"], 96.0, "{done}");
    let waits = laptop.json(&["cloud", "job", &second]).await;
    assert!(waits["result"].is_null(), "{waits}");
    // Still so when the runtime starts again.
    server.ok(&serve).await;
    let waits = laptop.json(&["cloud", "job", &second]).await;
    assert!(waits["result"].is_null(), "{waits}");

    // A job with a model of its own is refused when that has no price.
    let own = queue("Create greeting.txt", &["--model", "ollama/other"]).await;
    serve.retain(|a| *a != "50");
    let at = serve.iter().position(|a| *a == "--max-usd-per-day");
    serve.insert(at.expect("flag") + 1, "500");
    serve.push("--allow-job-model");
    server.ok(&serve).await;
    let no = laptop.json(&["cloud", "job", &own]).await;
    assert_eq!(no["result"]["state"], "REFUSED", "{no}");
    let done = laptop.json(&["cloud", "job", &second]).await;
    assert_eq!(done["result"]["cost_usd"], 96.0, "{done}");
}
