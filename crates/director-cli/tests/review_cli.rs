//! Parity O-F rows from the command line: a change is seen, commented,
//! committed and pushed, and every line knows who wrote it. The remote is a
//! folder; nothing leaves this computer.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn director_bin() -> PathBuf {
    std::env::var_os("DIRECTOR_TEST_BIN")
        .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from)
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

struct Env {
    home: PathBuf,
    repo: PathBuf,
}

impl Env {
    fn try_run(&self, args: &[&str]) -> Output {
        Command::new(director_bin())
            .args(args)
            .arg("--repo")
            .arg(&self.repo)
            .env("DIRECTOR_HOME", &self.home)
            .output()
            .expect("director")
    }

    fn run(&self, args: &[&str]) -> String {
        let out = self.try_run(args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut all = args.to_vec();
        all.push("--json");
        serde_json::from_str(&self.run(&all)).expect("json")
    }
}

#[test]
fn a_change_is_commented_committed_pushed_and_attributed() {
    let t = tempfile::tempdir().expect("tmp");
    let e = Env {
        home: t.path().join("home"),
        repo: t.path().join("shop"),
    };
    let remote = t.path().join("remote");
    for d in [&e.repo, &remote] {
        std::fs::create_dir_all(d).expect("dir");
    }
    git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    git(&e.repo, &["init", "-q", "-b", "main"]);
    for (k, v) in [
        ("user.name", "Sam"),
        ("user.email", "sam@example.invalid"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(&e.repo, &["config", k, v]);
    }
    let file = e.repo.join("a.txt");
    std::fs::write(&file, "one\ntwo\nthree\n").expect("write");
    git(&e.repo, &["add", "-A"]);
    git(&e.repo, &["commit", "-qm", "first"]);
    git(
        &e.repo,
        &["remote", "add", "origin", &remote.display().to_string()],
    );
    git(&e.repo, &["push", "-qu", "origin", "main"]);
    e.run(&["versions", "init"]);

    std::fs::write(&file, "one\nTWO\nthree\n").expect("write");
    let s = e.json(&["git", "status"]);
    assert_eq!(s["changes"][0]["path"], "a.txt");
    assert_eq!(s["changes"][0]["unstaged"], "modified");

    // Two comments make one task, about the lines they were put on.
    e.run(&["comments", "add", "a.txt", "2", "-m", "Why capitals?"]);
    e.run(&["comments", "add", "a.txt", "1-3", "-m", "Sort these."]);
    let task = e.run(&["comments", "send", "--print"]);
    for want in ["a.txt", "TWO", "Why capitals?", "Sort these."] {
        assert!(task.contains(want), "{want}: {task}");
    }
    assert_eq!(
        e.json(&["comments", "list"]).as_array().map(Vec::len),
        Some(2),
        "printing the task sends nothing"
    );

    // A saved line is the user's; one that no version holds is nobody's yet.
    let by = |line: usize| e.json(&["versions", "blame", "a.txt"])[line - 1]["by"].clone();
    assert_eq!(by(1), "user");
    assert_eq!(by(2), Value::Null);

    e.run(&["git", "stage", "a.txt"]);
    e.run(&["git", "commit", "-m", "fix: capitals"]);
    let s = e.json(&["git", "status"]);
    assert_eq!((&s["ahead"], &s["behind"]), (&1.into(), &0.into()));
    e.run(&["git", "push"]);
    assert_eq!(e.json(&["git", "status"])["ahead"], 0);
    assert_eq!(e.json(&["git", "graph"])[0]["subject"], "fix: capitals");

    // The default branch is never replaced, and no commit is empty.
    assert!(!e.try_run(&["git", "push", "--force"]).status.success());
    assert!(
        !e.try_run(&["git", "commit", "-m", "again"])
            .status
            .success()
    );
}
