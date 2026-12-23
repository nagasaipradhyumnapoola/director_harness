//! §148 Native version control: a project without Git, changed by an
//! agent, a terminal command, an editor and the user; then checkpoints,
//! branching, comparison, restoration and conflict resolution, all through
//! the real `director` binary.
//!
//! Git is made unavailable to every command: on Unix a `git` that only
//! records that it was called and fails comes first on PATH; on Windows
//! PATH holds only the system folders, which have no Git. Version control
//! must work regardless, and on Unix the record proves `director versions`
//! never even tried Git.

use std::path::{Path, PathBuf};

use axum::{Json, routing::post};
use serde_json::{Value, json};

/// The program under test. `DIRECTOR_TEST_BIN` names it when the tests were
/// built on another system than they run on.
fn program() -> std::path::PathBuf {
    std::env::var_os("DIRECTOR_TEST_BIN")
        .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), Into::into)
}

/// A model that writes greeting.txt once, then reports.
async fn scripted(Json(req): Json<Value>) -> Json<Value> {
    let wrote = req["messages"]
        .as_array()
        .is_some_and(|m| m.iter().any(|m| m["role"] == "tool"));
    let message = if wrote {
        json!({"role": "assistant", "content": "Created greeting.txt."})
    } else {
        json!({"role": "assistant", "content": null, "tool_calls": [{
            "id": "call_1", "type": "function",
            "function": {"name": "write_file",
                         "arguments": "{\"path\":\"greeting.txt\",\"content\":\"hello\\n\"}"}}]})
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
    path: String,
    git_calls: PathBuf,
}

impl Env {
    async fn director(&self, args: &[&str]) -> (bool, String, String) {
        let out = tokio::process::Command::new(program())
            .args(args)
            .arg("--repo")
            .arg(&self.repo)
            .env("DIRECTOR_HOME", &self.home)
            .env("PATH", &self.path)
            .env("DIRECTOR_GIT_CALLS", &self.git_calls)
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
}

fn write(root: &Path, rel: &str, text: &str) {
    std::fs::write(root.join(rel), text).expect("write");
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).expect("read")
}

/// A PATH with no usable Git.
fn path_without_git(tmp: &Path, calls: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let bin = tmp.join("fakebin");
        std::fs::create_dir_all(&bin).expect("bin");
        let git = bin.join("git");
        std::fs::write(
            &git,
            format!(
                "#!/bin/sh\necho \"$@\" >> '{}'\necho 'git is not available' >&2\nexit 127\n",
                calls.display()
            ),
        )
        .expect("fake git");
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        format!("{}:/usr/bin:/bin", bin.display())
    }
    #[cfg(windows)]
    {
        let _ = (tmp, calls);
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let p = format!(r"{root}\System32;{root};{root}\System32\Wbem");
        assert!(
            !p.split(';').any(|d| Path::new(d).join("git.exe").exists()),
            "the system folders must not hold Git for this test"
        );
        p
    }
}

fn ids(log: &Value) -> Vec<String> {
    log.as_array()
        .expect("log")
        .iter()
        .map(|r| r["id"].as_str().expect("id").to_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn s148_native_version_control_without_git() {
    let tmp = tempfile::tempdir().expect("tmp");
    let repo = tmp.path().join("notes-app");
    std::fs::create_dir_all(&repo).expect("repo");
    let git_calls = tmp.path().join("git-calls.txt");
    let env = Env {
        home: tmp.path().join("home"),
        path: path_without_git(tmp.path(), &git_calls),
        repo: repo.clone(),
        git_calls: git_calls.clone(),
    };
    write(
        &repo,
        "notes.md",
        "# Notes\nfirst idea\nsecond idea\nthird idea\n",
    );
    write(&repo, "todo.txt", "buy milk\n");

    // 1. A project without Git gets version history.
    let out = env.ok(&["versions", "init"]).await;
    assert!(out.contains("Version history started"), "{out}");
    let baseline = env.json(&["versions", "show", "HEAD"]).await;
    let baseline_id = baseline["id"].as_str().expect("id").to_owned();
    assert_eq!(baseline["version"]["kind"], "baseline");
    assert_eq!(baseline["version"]["files"], 2);

    // 2. An agent changes the project through `director run`.
    let model = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}/v1", model.local_addr().expect("addr"));
    tokio::spawn(async move {
        let app = axum::Router::new().route("/v1/chat/completions", post(scripted));
        axum::serve(model, app).await.expect("model");
    });
    let check = if cfg!(windows) {
        "type greeting.txt"
    } else {
        "cat greeting.txt"
    };
    let (ok, out, err) = env
        .director(&[
            "run",
            "--task",
            "Create greeting.txt containing hello",
            "--model",
            "ollama/scripted",
            "--base-url",
            &url,
            "--check",
            check,
        ])
        .await;
    assert!(ok, "run failed\n{out}\n{err}");
    assert_eq!(read(&repo, "greeting.txt"), "hello\n");
    let after_run = env.json(&["versions", "show", "HEAD"]).await;
    assert_eq!(after_run["version"]["kind"], "verified");
    assert_eq!(after_run["version"]["created_by"], "director");
    assert_eq!(
        after_run["version"]["tasks"].as_array().map(Vec::len),
        Some(1)
    );
    assert_eq!(
        after_run["verification"]["state"], "verified",
        "{after_run}"
    );
    assert_eq!(after_run["changes"]["added"], json!(["greeting.txt"]));
    // The checkpoint holds Director's state too: the journal of the run.
    assert!(after_run["version"]["state"].is_string());
    assert!(after_run["version"]["execution_event_cursor"].as_i64() > Some(0));
    let run_version = after_run["id"].as_str().expect("id").to_owned();

    // 3. A terminal command, an editor and the user change files.
    let shell = if cfg!(windows) {
        std::process::Command::new("cmd")
            .args(["/C", "echo built>build-info.txt"])
            .current_dir(&repo)
            .status()
    } else {
        std::process::Command::new("sh")
            .args(["-c", "echo built > build-info.txt"])
            .current_dir(&repo)
            .status()
    };
    assert!(shell.expect("shell").success());
    // Editors save through a temporary file and a rename.
    write(
        &repo,
        ".notes.md.swp",
        "# Notes\nfirst idea\nsecond idea\nthird idea\nfourth idea\n",
    );
    std::fs::rename(repo.join(".notes.md.swp"), repo.join("notes.md")).expect("editor save");
    std::fs::rename(repo.join("todo.txt"), repo.join("todo-list.txt")).expect("user rename");
    let status = env.json(&["versions", "status"]).await;
    assert_eq!(
        status["changes"]["added"],
        json!(["build-info.txt", "todo-list.txt"])
    );
    assert_eq!(status["changes"]["modified"], json!(["notes.md"]));
    assert_eq!(status["changes"]["removed"], json!(["todo.txt"]));
    env.ok(&["versions", "checkpoint", "-m", "Edits by hand"])
        .await;

    // Verification belongs to content: the verified run's version keeps it;
    // the new version is not verified just because its parent was.
    let edited = env.json(&["versions", "show", "HEAD"]).await;
    assert_eq!(edited["verification"]["state"], "stale", "{edited}");
    let run_now = env.json(&["versions", "show", &run_version]).await;
    assert_eq!(run_now["verification"]["state"], "verified");

    // 4. Branching and comparison.
    env.ok(&["versions", "branch", "experiment"]).await;
    env.ok(&["versions", "switch", "experiment"]).await;
    write(
        &repo,
        "notes.md",
        "# Notes\nfirst idea, refined\nsecond idea\nthird idea\nfourth idea\n",
    );
    write(&repo, "draft.txt", "an experiment\n");
    env.ok(&["versions", "checkpoint", "-m", "Experiment"])
        .await;
    env.ok(&["versions", "switch", "main"]).await;
    assert!(
        !repo.join("draft.txt").exists(),
        "switching changes the files"
    );
    write(
        &repo,
        "notes.md",
        "# Notes\nfirst idea, shortened\nsecond idea\nthird idea\nfourth idea\n",
    );
    env.ok(&["versions", "checkpoint", "-m", "Main edit"]).await;
    let diff = env.json(&["versions", "diff", "main", "experiment"]).await;
    assert_eq!(diff["added"], json!(["draft.txt"]));
    assert_eq!(diff["modified"], json!(["notes.md"]));
    let file_diff = env
        .ok(&[
            "versions",
            "diff",
            "main",
            "experiment",
            "--file",
            "notes.md",
        ])
        .await;
    assert!(
        file_diff.contains("-first idea, shortened") && file_diff.contains("+first idea, refined"),
        "{file_diff}"
    );

    // 5. Conflict resolution: both branches changed the same line.
    let (ok, out, _) = env.director(&["versions", "merge", "experiment"]).await;
    assert!(!ok, "a conflicting merge reports failure: {out}");
    assert!(out.contains("notes.md"), "{out}");
    let marked = read(&repo, "notes.md");
    assert!(
        marked.contains("<<<<<<< main") && marked.contains(">>>>>>> experiment"),
        "{marked}"
    );
    assert_eq!(
        read(&repo, "draft.txt"),
        "an experiment\n",
        "clean changes arrive"
    );
    let (ok, _, err) = env.director(&["versions", "merge", "--continue"]).await;
    assert!(!ok && err.contains("conflict markers remain"), "{err}");
    write(
        &repo,
        "notes.md",
        "# Notes\nfirst idea, refined and short\nsecond idea\nthird idea\nfourth idea\n",
    );
    env.ok(&["versions", "merge", "--continue"]).await;
    let merged = env.json(&["versions", "show", "HEAD"]).await;
    assert_eq!(merged["version"]["kind"], "merge");
    assert_eq!(
        merged["version"]["parents"].as_array().map(Vec::len),
        Some(2)
    );

    // 6. Restoration: a deleted file comes back on its own, then the whole
    //    project goes back to the baseline without losing anything.
    std::fs::remove_file(repo.join("greeting.txt")).expect("delete");
    let deleted = env.json(&["versions", "deleted"]).await;
    assert_eq!(deleted[0][0], "greeting.txt");
    env.ok(&[
        "versions",
        "restore",
        &run_version,
        "--path",
        "greeting.txt",
    ])
    .await;
    assert_eq!(read(&repo, "greeting.txt"), "hello\n");
    write(&repo, "unsaved.txt", "work not yet checkpointed\n");
    let restored = env.json(&["versions", "restore", &baseline_id]).await;
    assert!(
        restored["recovery"].is_string(),
        "unsaved work was kept: {restored}"
    );
    let mut names: Vec<String> = std::fs::read_dir(&repo)
        .expect("ls")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["notes.md", "todo.txt"]);
    assert_eq!(
        read(&repo, "notes.md"),
        "# Notes\nfirst idea\nsecond idea\nthird idea\n"
    );
    // The unsaved file is in the recovery version, and every version made
    // along the way is still in the history.
    let recovery = restored["recovery"].as_str().expect("recovery");
    let kept = env
        .ok(&["versions", "show", recovery, "--file", "unsaved.txt"])
        .await;
    assert_eq!(kept.replace("\r\n", "\n"), "work not yet checkpointed\n");
    let log = env.json(&["versions", "log", "--limit", "100"]).await;
    let all = ids(&log);
    assert!(all.contains(&baseline_id) && all.contains(&run_version));
    assert!(all.len() >= 9, "nothing was erased: {} versions", all.len());

    // 7. The store is intact, and the project holds only its own files.
    env.ok(&["versions", "verify"]).await;
    assert!(!repo.join(".git").exists());
    assert!(!repo.join(".director").exists());
    #[cfg(unix)]
    {
        // The run may probe for Git (diffs for review); version control never does.
        let _ = std::fs::remove_file(&git_calls);
        env.ok(&["versions", "log"]).await;
        env.ok(&["versions", "status"]).await;
        env.ok(&["versions", "checkpoint", "-m", "probe"]).await;
        assert!(!git_calls.exists(), "versions called git");
    }
}
