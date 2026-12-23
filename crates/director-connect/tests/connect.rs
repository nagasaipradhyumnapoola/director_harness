//! The Git panel on real repositories, and the services through stand-ins:
//! a `gh` that prints what it was given to print, and a local server that
//! answers as Linear and Jira do.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use director_connect::accounts::{JiraAt, LinearAt, Saved, Trackers, entry};
use director_connect::forge::{CheckState, Forge, Host, Method, stack};
use director_connect::git::{Git, Side};
use director_connect::issues::{Issues, Tracker};
use director_connect::{Programs, TroubleKind};
use director_providers::keys::{KeyStore, MemoryKeys};
use serde_json::{Value, json};

fn sh(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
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

fn new_repo(dir: &Path) {
    std::fs::create_dir_all(dir).expect("mkdir");
    sh(dir, &["init", "-q", "-b", "main"]);
    identity(dir);
}

fn identity(dir: &Path) {
    for (k, v) in [
        ("user.name", "t"),
        ("user.email", "t@example.invalid"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        sh(dir, &["config", k, v]);
    }
}

fn write(dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join(name), text).expect("write");
}

#[tokio::test]
async fn a_change_is_staged_committed_pushed_and_a_conflict_settled() {
    let t = tempfile::tempdir().expect("tmp");
    let (repo, bare, other) = (
        t.path().join("repo"),
        t.path().join("bare"),
        t.path().join("other"),
    );
    new_repo(&repo);
    std::fs::create_dir_all(&bare).expect("mkdir");
    sh(&bare, &["init", "-q", "--bare", "-b", "main"]);
    let programs = Programs::on_path();
    let git = Git {
        programs: &programs,
        repo: &repo,
    };
    assert_eq!(git.status().await.expect("status").head, None);
    assert!(git.graph(10).await.expect("empty graph").is_empty());

    write(&repo, "a.txt", "one\n");
    write(&repo, "b c.txt", "two\n");
    assert!(git.commit("nothing staged").await.is_err());
    git.stage(&["a.txt".into(), "b c.txt".into()])
        .await
        .expect("stage");
    git.unstage(&["b c.txt".into()]).await.expect("unstage");
    let s = git.status().await.expect("status");
    assert_eq!(s.changes[0].staged, Some("added"));
    assert_eq!(s.changes[1].unstaged, Some("untracked"));
    assert!(git.commit("  ").await.is_err(), "an empty message");
    let first = git.commit("feat: one\n\nwhy").await.expect("commit");

    // A file name that looks like a pattern is only that file.
    write(&repo, "[ab].txt", "x\n");
    write(&repo, "a.txt", "one  \n");
    git.stage(&["[ab].txt".into()]).await.expect("stage");
    let s = git.status().await.expect("status");
    let a = s.changes.iter().find(|c| c.path == "a.txt").expect("a");
    assert_eq!((a.staged, a.unstaged), (None, Some("modified")));
    assert!(
        git.diff(Some("a.txt"), false, false)
            .await
            .expect("diff")
            .contains("+one  ")
    );
    assert!(
        git.diff(Some("a.txt"), false, true)
            .await
            .expect("diff")
            .is_empty(),
        "only spaces changed"
    );
    git.stage(&["a.txt".into(), "b c.txt".into()])
        .await
        .expect("stage");
    git.commit("feat: two").await.expect("commit");

    // No remote yet, then a push that sets the upstream.
    assert!(git.push(false).await.is_err());
    sh(&repo, &["remote", "add", "origin", &bare.to_string_lossy()]);
    assert_eq!(git.push(false).await.expect("push"), "origin/main");
    let s = git.status().await.expect("status");
    assert_eq!(s.upstream.as_deref(), Some("origin/main"));
    assert_eq!((s.ahead, s.behind), (0, 0));
    let e = git.push(true).await.expect_err("the default branch");
    assert_eq!(e.kind, TroubleKind::Protected);

    // Someone else pushes to the same branch: a lease does not replace it.
    sh(&repo, &["switch", "-q", "-c", "work"]);
    write(&repo, "a.txt", "mine\n");
    git.stage(&["a.txt".into()]).await.expect("stage");
    git.commit("mine").await.expect("commit");
    git.push(false).await.expect("push work");
    sh(
        t.path(),
        &[
            "clone",
            "-q",
            "-b",
            "work",
            &bare.to_string_lossy(),
            "other",
        ],
    );
    identity(&other);
    write(&other, "a.txt", "theirs\n");
    sh(&other, &["commit", "-q", "-am", "theirs"]);
    sh(&other, &["push", "-q"]);
    write(&repo, "a.txt", "mine again\n");
    git.stage(&["a.txt".into()]).await.expect("stage");
    git.commit("again").await.expect("commit");
    for force in [false, true] {
        let e = git.push(force).await.expect_err("they are ahead");
        assert_eq!(e.kind, TroubleKind::Behind, "{e:?}");
    }

    // Seen, merged, in conflict, and settled each way.
    git.fetch().await.expect("fetch");
    assert_eq!(git.status().await.expect("status").behind, 1);
    let merge = || {
        std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["merge", "-q", "origin/work"])
            .output()
            .expect("merge")
    };
    assert!(!merge().status.success());
    let s = git.status().await.expect("status");
    assert_eq!(s.operation, Some("merge"));
    assert!(s.changes.iter().any(|c| c.conflict && c.path == "a.txt"));
    let e = git.commit("too early").await.expect_err("conflict");
    assert_eq!(e.kind, TroubleKind::Conflict);
    assert!(git.resolve("a.txt", Side::Edited).await.is_err(), "markers");
    git.operation(false).await.expect("abort");
    assert_eq!(git.status().await.expect("status").operation, None);
    assert!(!merge().status.success());
    git.resolve("a.txt", Side::Theirs).await.expect("theirs");
    assert_eq!(
        std::fs::read_to_string(repo.join("a.txt")).expect("a"),
        "theirs\n"
    );
    git.operation(true).await.expect("continue");
    git.push(false).await.expect("push the merge");

    let g = git.graph(50).await.expect("graph");
    assert_eq!(g[0].parents.len(), 2, "{g:?}");
    assert!(g[0].refs.iter().any(|r| r.contains("work")));
    assert_eq!(g.last().map(|c| c.id.as_str()), Some(first.as_str()));
    assert_eq!(
        git.subjects_since("main").await.expect("since").len(),
        4,
        "three commits and the merge"
    );
}

/// Looking at a repository, and staging in it, runs no program that its own
/// configuration or a submodule's names.
#[tokio::test]
async fn a_repository_names_no_program_to_run_and_no_default_is_guessed() {
    let t = tempfile::tempdir().expect("tmp");
    let (repo, sub, ran) = (
        t.path().join("repo"),
        t.path().join("repo").join("lib"),
        t.path().join("ran"),
    );
    let touch = format!("touch '{}'", ran.to_string_lossy().replace('\\', "/"));
    new_repo(&repo);
    new_repo(&sub);
    write(&sub, ".gitattributes", "* filter=x\n");
    write(&sub, "a.txt", "one\n");
    sh(&sub, &["add", "."]);
    sh(&sub, &["commit", "-q", "-m", "sub"]);
    write(&repo, "b.txt", "one\n");
    sh(&repo, &["add", "."]);
    sh(&repo, &["commit", "-q", "-m", "first"]);
    let programs = Programs::on_path();
    let git = Git {
        programs: &programs,
        repo: &repo,
    };
    // Same size, another time: git has to read the file to know.
    sh(
        &sub,
        &["config", "filter.x.clean", &format!("{touch}; cat")],
    );
    write(&sub, "a.txt", "two\n");
    write(&repo, "b.txt", "two\n");
    let s = git.status().await.expect("status");
    assert_eq!(s.changes.len(), 1, "{:?}", s.changes);
    git.diff(None, false, false).await.expect("diff");
    let e = git.stage(&["lib".into()]).await.expect_err("its filter");
    assert!(e.message.contains("filter.x.clean"), "{e}");
    git.stage(&["b.txt".into()]).await.expect("another file");
    assert!(!ran.exists(), "the submodule's filter ran");
    // However the path is written, and from wherever.
    std::fs::create_dir_all(repo.join("app")).expect("mkdir");
    let from_app = Git {
        programs: &programs,
        repo: &repo.join("app"),
    };
    for p in ["./lib", "lib/", "app/../lib", "."] {
        assert!(git.stage(&[p.into()]).await.is_err(), "{p}");
    }
    assert!(from_app.stage(&["../lib".into()]).await.is_err());
    for p in ["LIB", "l*", ":(icase)LIB", ":/"] {
        let _ = git.stage(&[p.into()]).await;
        let _ = from_app.stage(&[p.into()]).await;
    }
    assert!(!ran.exists(), "the submodule's filter ran");
    // One inside it is looked at as well.
    sh(&sub, &["config", "--unset", "filter.x.clean"]);
    let deep = sub.join("deep");
    new_repo(&deep);
    write(&deep, ".gitattributes", "* filter=z\n");
    write(&deep, "c.txt", "one\n");
    sh(&deep, &["add", "."]);
    sh(&deep, &["commit", "-q", "-m", "deep"]);
    sh(&sub, &["add", "deep"]);
    sh(&sub, &["commit", "-q", "-m", "with deep"]);
    sh(
        &deep,
        &["config", "filter.z.clean", &format!("{touch}; cat")],
    );
    write(&deep, "c.txt", "two\n");
    let e = git.stage(&["lib".into()]).await.expect_err("deeper");
    assert!(e.message.contains("filter.z.clean"), "{e}");
    sh(&deep, &["config", "--unset", "filter.z.clean"]);
    git.stage(&["lib".into()]).await.expect("nothing left");
    // Nor does staging run a hook.
    let hook = repo.join(".git/hooks/post-index-change");
    write(
        &repo,
        ".git/hooks/post-index-change",
        &format!("#!/bin/sh\n{touch}\n"),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).expect("mode");
    }
    write(&repo, "b.txt", "three\n");
    git.stage(&["b.txt".into()]).await.expect("stage");
    git.unstage(&["b.txt".into()]).await.expect("unstage");
    assert!(!ran.exists(), "a hook ran");
    std::fs::remove_file(&hook).expect("remove");

    // The repository's own: every command that reads files refuses.
    sh(
        &repo,
        &["config", "filter.y.clean", &format!("{touch}; cat")],
    );
    write(&repo, ".git/info/attributes", "* filter=y\n");
    assert!(git.unstage(&["b.txt".into()]).await.is_err());
    assert!(git.commit("no").await.is_err());
    assert!(git.pull().await.is_err());
    sh(&repo, &["config", "--unset", "filter.y.clean"]);
    assert!(!ran.exists(), "the repository's filter ran");

    // A missing object is not fetched with a program it names.
    let id = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["rev-parse", "HEAD:b.txt"])
        .output()
        .expect("id");
    let id = String::from_utf8_lossy(&id.stdout).trim().to_owned();
    let object = repo.join(".git/objects").join(&id[..2]).join(&id[2..]);
    let mut may = std::fs::metadata(&object).expect("object").permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    may.set_readonly(false);
    std::fs::set_permissions(&object, may).expect("writable");
    std::fs::remove_file(&object).expect("remove");
    for (k, v) in [
        ("core.repositoryformatversion", "1"),
        ("extensions.partialClone", "origin"),
        ("remote.origin.promisor", "true"),
        ("remote.origin.url", "ssh://127.0.0.1/x"),
        ("core.sshCommand", touch.as_str()),
    ] {
        sh(&repo, &["config", k, v]);
    }
    assert!(git.blob("b.txt", false).await.expect("blob").is_none());
    assert!(!ran.exists(), "a lazy fetch ran its program");

    // The remote's default is `trunk`, which this clone never learned.
    let (bare, work) = (t.path().join("bare"), t.path().join("work"));
    let bare_name = bare.to_string_lossy().into_owned();
    sh(
        t.path(),
        &["init", "-q", "--bare", "-b", "trunk", &bare_name],
    );
    new_repo(&work);
    sh(&work, &["switch", "-q", "-c", "trunk"]);
    write(&work, "a", "a");
    sh(&work, &["add", "."]);
    sh(&work, &["commit", "-q", "-m", "first"]);
    sh(&work, &["remote", "add", "origin", &bare_name]);
    let git = Git {
        programs: &programs,
        repo: &work,
    };
    let e = git.push(true).await.expect_err("it says nothing yet");
    assert_eq!(e.kind, TroubleKind::Protected, "{e}");
    git.push(false).await.expect("first push");
    let e = git.push(true).await.expect_err("the default");
    assert!(e.message.contains("trunk is the default"), "{e}");

    // What counts is where it is pushed, each of those places.
    let other = t.path().join("other");
    let other_name = other.to_string_lossy().into_owned();
    sh(
        t.path(),
        &["init", "-q", "--bare", "-b", "side", &other_name],
    );
    sh(&work, &["switch", "-q", "-c", "side"]);
    git.push(false).await.expect("side");
    git.push(true).await.expect("not the default there");
    sh(&work, &["push", "-q", &other_name, "side"]);
    for urls in [vec![&other_name], vec![&bare_name, &other_name]] {
        let _ = std::process::Command::new("git")
            .arg("-C")
            .arg(&work)
            .args(["config", "--unset-all", "remote.origin.pushurl"])
            .status();
        for u in urls {
            sh(&work, &["config", "--add", "remote.origin.pushurl", u]);
        }
        let e = git.push(true).await.expect_err("the default there");
        assert!(e.message.contains("side is the default"), "{e}");
    }
    // An address that asking would rewrite again is not asked.
    sh(&work, &["config", "--unset-all", "remote.origin.pushurl"]);
    sh(&work, &["config", "remote.origin.pushurl", "first:x"]);
    for (from, to) in [("first:x", "second:x"), ("second:x", bare_name.as_str())] {
        sh(&work, &["config", &format!("url.{to}.insteadOf"), from]);
    }
    let e = git.push(true).await.expect_err("rewritten");
    assert!(e.message.contains("rewrites"), "{e}");
}

#[tokio::test]
async fn a_project_in_a_subfolder_sees_new_files_and_many_at_once() {
    let t = tempfile::tempdir().expect("tmp");
    let top = t.path().join("repo");
    new_repo(&top);
    let app = top.join("app");
    std::fs::create_dir_all(top.join("lib")).expect("mkdir");
    std::fs::create_dir_all(&app).expect("mkdir");
    write(&app, "x.txt", "one\n");
    write(&top, "lib/y.txt", "one\n");
    sh(&top, &["add", "-A"]);
    sh(&top, &["commit", "-qm", "one"]);
    write(&app, "x.txt", "two\n");
    write(&top, "lib/y.txt", "two\n");
    write(&app, "new.txt", "fresh\n");
    let programs = Programs::on_path();
    let git = Git {
        programs: &programs,
        repo: &app,
    };
    let s = git.status().await.expect("status");
    let names: Vec<&str> = s.changes.iter().map(|c| c.path.as_str()).collect();
    for n in ["x.txt", "new.txt", "../lib/y.txt"] {
        assert!(names.contains(&n), "{names:?}");
    }
    let d = git.diff(Some("new.txt"), false, false).await.expect("new");
    assert!(d.contains("+fresh"), "{d}");
    // Only a new file of the repository is read that way.
    std::fs::write(t.path().join("private.txt"), "secret\n").expect("write");
    let d = git.diff(Some("../../private.txt"), false, false).await;
    assert!(d.map_or(true, |d| !d.contains("secret")));
    assert_eq!(
        git.blob("x.txt", false).await.expect("blob"),
        Some(b"one\n".to_vec())
    );
    assert_eq!(git.blob("new.txt", false).await.expect("blob"), None);

    // A name that looks like a pattern is still only that file.
    for n in ["a[1].txt", "a1.txt"] {
        write(&app, n, "x\n");
    }
    git.stage(&["a[1].txt".into()]).await.expect("stage");
    let s = git.status().await.expect("status");
    let staged: Vec<&str> = s
        .changes
        .iter()
        .filter(|c| c.staged.is_some())
        .map(|c| c.path.as_str())
        .collect();
    assert_eq!(staged, ["a[1].txt"]);
    git.unstage(&["a[1].txt".into()]).await.expect("unstage");
    for n in ["a[1].txt", "a1.txt"] {
        std::fs::remove_file(app.join(n)).expect("remove");
    }

    let many: Vec<String> = (0..700)
        .map(|i| format!("{}-{i}.txt", "a-rather-long-file-name-for-a-command-line"))
        .collect();
    for n in &many {
        write(&app, n, "x\n");
    }
    git.stage(&many).await.expect("stage many");
    git.stage(&["../lib/y.txt".into()]).await.expect("outside");
    let s = git.status().await.expect("status");
    let staged = s.changes.iter().filter(|c| c.staged.is_some()).count();
    assert_eq!(staged, 701);

    // A program the repository's own configuration names is never run.
    sh(&top, &["config", "filter.x.clean", "cat"]);
    let e = git.status().await.expect_err("filter");
    assert!(e.message.contains("filter.x.clean"), "{e}");
    assert!(git.stage(&["x.txt".into()]).await.is_err());
}

/// A `gh` or `glab` that answers `<first>_<second>.json` from its folder,
/// writes down how it was called, and fails with `fail.txt` if there is one.
fn stand_in(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).expect("mkdir");
    #[cfg(windows)]
    {
        let p = dir.join("gh.cmd");
        std::fs::write(
            &p,
            "@echo off\r\n\
             echo %*>>\"%~dp0calls.txt\"\r\n\
             if \"%1 %2\"==\"api rate_limit\" (type \"%~dp0api_rate_limit.json\" & exit /b 0)\r\n\
             if exist \"%~dp0fail.txt\" (type \"%~dp0fail.txt\" 1>&2 & exit /b 1)\r\n\
             if exist \"%~dp0%1_%2.json\" type \"%~dp0%1_%2.json\"\r\n\
             exit /b 0\r\n",
        )
        .expect("write");
        p
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("gh");
        std::fs::write(
            &p,
            "#!/bin/sh\nd=$(dirname \"$0\")\necho \"$@\" >> \"$d/calls.txt\"\n\
             if [ \"$1 $2\" = \"api rate_limit\" ]; then cat \"$d/api_rate_limit.json\"; exit 0; fi\n\
             if [ -f \"$d/fail.txt\" ]; then cat \"$d/fail.txt\" >&2; exit 1; fi\n\
             if [ -f \"$d/$1_$2.json\" ]; then cat \"$d/$1_$2.json\"; fi\nexit 0\n",
        )
        .expect("write");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("mode");
        p
    }
}

fn calls(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("calls.txt"))
        .unwrap_or_default()
        // cmd.exe shows an argument with `=` in quotes.
        .replace('"', "")
}

#[tokio::test]
async fn a_pull_request_shows_its_checks_and_limits_are_explained() {
    let t = tempfile::tempdir().expect("tmp");
    let repo = t.path().join("repo");
    new_repo(&repo);
    sh(
        &repo,
        &["remote", "add", "origin", "https://github.com/a/b.git"],
    );
    let bin = t.path().join("bin");
    let programs = Programs {
        gh: Some(stand_in(&bin)),
        ..Programs::on_path()
    };
    let f = Forge::of(&programs, &repo, None).await.expect("github");
    assert_eq!(f.host, Host::GitHub);
    let pull = json!({
        "number": 7, "title": "Add x", "body": "b", "url": "https://github.com/a/b/pull/7",
        "state": "OPEN", "isDraft": false, "headRefName": "x", "baseRefName": "main",
        "author": {"login": "me"}, "reviewDecision": "REVIEW_REQUIRED",
        "mergeable": "MERGEABLE", "autoMergeRequest": null,
        "statusCheckRollup": [
            {"__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "FAILURE", "detailsUrl": "https://ci/1"},
            {"__typename": "CheckRun", "name": "lint", "status": "IN_PROGRESS", "conclusion": ""},
            {"__typename": "StatusContext", "context": "deploy", "state": "SUCCESS", "targetUrl": ""}
        ]
    });
    write(&bin, "pr_view.json", &pull.to_string());
    let p = f.pull(None).await.expect("pull");
    assert_eq!((p.number, p.state.as_str()), (7, "open"));
    assert_eq!(p.review.as_deref(), Some("review required"));
    assert_eq!(p.mergeable, Some(true));
    let states: Vec<_> = p
        .checks
        .iter()
        .map(|c| (c.name.as_str(), c.state))
        .collect();
    assert_eq!(
        states,
        [
            ("test", CheckState::Failed),
            ("lint", CheckState::Running),
            ("deploy", CheckState::Passed)
        ]
    );
    assert!(f.pull(Some("--web")).await.is_err(), "not an option");

    write(
        &bin,
        "pr_list.json",
        &json!([
            {"number": 8, "headRefName": "y", "baseRefName": "x", "state": "OPEN"},
            {"number": 7, "headRefName": "x", "baseRefName": "main", "state": "OPEN"}
        ])
        .to_string(),
    );
    let all = f.pulls().await.expect("pulls");
    let order: Vec<u64> = stack(&all, "y").iter().map(|p| p.number).collect();
    assert_eq!(order, [7, 8]);
    f.retarget(8, "main").await.expect("retarget");
    f.merge(7, Method::Squash, true).await.expect("auto-merge");
    f.hold(7).await.expect("hold");
    let c = calls(&bin);
    assert!(c.contains("pr edit 8 --base main"), "{c}");
    assert!(c.contains("pr merge 7 --squash --auto"), "{c}");
    assert!(c.contains("pr merge 7 --disable-auto"), "{c}");

    write(
        &bin,
        "issue_view.json",
        &json!({"number": 3, "title": "Bug", "state": "OPEN", "labels": [{"name": "p1"}], "assignees": [{"login": "me"}], "url": "u", "body": ""})
            .to_string(),
    );
    let i = f.issue("#3").await.expect("issue");
    assert_eq!((i.key.as_str(), i.labels[0].as_str()), ("3", "p1"));
    write(
        &bin,
        "project_item-list.json",
        &json!({"items": [{"title": "Card", "status": "Doing", "content": {"url": "u"}}]})
            .to_string(),
    );
    assert_eq!(f.cards("@me", 1).await.expect("cards")[0].status, "Doing");

    // Out of allowance: said so, with when it is back.
    write(
        &bin,
        "api_rate_limit.json",
        &json!({"resources": {
            "core": {"limit": 5000, "remaining": 4000, "reset": 1_900_000_000},
            "graphql": {"limit": 5000, "remaining": 0, "reset": 1_900_000_600}
        }})
        .to_string(),
    );
    write(
        &bin,
        "fail.txt",
        "GraphQL: API rate limit exceeded (HTTP 403)",
    );
    let e = f.pull(None).await.expect_err("limited");
    assert_eq!(e.kind, TroubleKind::RateLimited);
    assert_eq!(e.resets_at.map(|t| t.timestamp()), Some(1_900_000_600));
    assert_eq!(f.allowances().await.expect("left")[0].remaining, 4000);

    let none = Programs {
        gh: None,
        ..programs.clone()
    };
    let e = Forge::of(&none, &repo, None)
        .await
        .expect("host")
        .pull(None)
        .await
        .expect_err("no gh");
    assert_eq!(e.kind, TroubleKind::NotInstalled);

    // A server whose name says nothing is named once, in the repository.
    let elsewhere = "https://code.example.invalid/a/b.git";
    sh(&repo, &["remote", "set-url", "origin", elsewhere]);
    let Err(e) = Forge::of(&programs, &repo, None).await else {
        panic!("nothing says what it is");
    };
    assert!(e.to_string().contains("director.forge"), "{e}");
    sh(&repo, &["config", "director.forge", "gitlab"]);
    let f = Forge::of(&programs, &repo, None).await.expect("named");
    assert_eq!(f.host, Host::GitLab);
}

#[tokio::test]
async fn a_merge_request_on_gitlab_shows_its_jobs() {
    let t = tempfile::tempdir().expect("tmp");
    let repo = t.path().join("repo");
    new_repo(&repo);
    let bin = t.path().join("bin");
    let programs = Programs {
        glab: Some(stand_in(&bin)),
        ..Programs::on_path()
    };
    write(
        &bin,
        "mr_view.json",
        &json!({"iid": 4, "title": "T", "state": "opened", "source_branch": "x", "target_branch": "main",
                "web_url": "u", "has_conflicts": true, "draft": true, "author": {"username": "me"}})
        .to_string(),
    );
    let f = Forge::of(&programs, &repo, Some(Host::GitLab))
        .await
        .expect("gitlab");
    let p = f.pull(None).await.expect("mr");
    assert_eq!((p.number, p.state.as_str(), p.draft), (4, "open", true));
    assert_eq!(p.mergeable, Some(false));
    f.merge(4, Method::Merge, true).await.expect("merge");
    assert!(calls(&bin).contains("mr merge 4 --yes --auto-merge=true"));
    assert!(f.boards("@me").await.is_err(), "projects are GitHub's");
}

type Seen = Arc<Mutex<Vec<(String, Value)>>>;

async fn linear(State(seen): State<Seen>, h: HeaderMap, Json(b): Json<Value>) -> Json<Value> {
    let auth = h
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let q = b["query"].as_str().unwrap_or_default().to_owned();
    seen.lock().expect("seen").push((auth, b.clone()));
    let issue = json!({"identifier": "ENG-1", "title": "Bug", "description": "d", "url": "u",
        "state": {"name": "Todo"}, "assignee": {"displayName": "me"}, "labels": {"nodes": [{"name": "p1"}]}});
    let data = if q.contains("issueUpdate") {
        json!({"issueUpdate": {"success": true}})
    } else if q.contains("commentCreate") {
        json!({"commentCreate": {"success": true}})
    } else if q.contains("states") {
        json!({"issue": {"id": "uuid-1", "team": {"states": {"nodes": [
            {"id": "s2", "name": "Done", "position": 2.0}, {"id": "s1", "name": "Todo", "position": 1.0}]}}}})
    } else if q.contains("issues(") {
        json!({"issues": {"nodes": [issue]}})
    } else if b["variables"]["id"] == "ENG-1" {
        json!({ "issue": issue })
    } else {
        return Json(json!({"errors": [{"message": "Entity not found: Issue"}]}));
    };
    Json(json!({ "data": data }))
}

async fn jira_search(
    State(seen): State<Seen>,
    h: HeaderMap,
    Query(q): Query<Value>,
) -> Json<Value> {
    let auth = h["authorization"].to_str().expect("auth").to_owned();
    seen.lock().expect("seen").push((auth, q));
    Json(
        json!({"issues": [{"key": "OPS-5", "fields": {"summary": "S", "status": {"name": "Open"}, "labels": []}}]}),
    )
}

async fn jira_moves(UrlPath(key): UrlPath<String>) -> Json<Value> {
    assert_eq!(key, "OPS-5");
    Json(json!({"transitions": [{"id": "31", "name": "Finish", "to": {"name": "Done"}}]}))
}

async fn jira_write(
    State(seen): State<Seen>,
    UrlPath(key): UrlPath<String>,
    Json(b): Json<Value>,
) -> Json<Value> {
    seen.lock().expect("seen").push((key, b));
    Json(json!({}))
}

#[tokio::test]
async fn linear_and_jira_issues_are_listed_moved_and_commented() {
    let seen: Seen = Arc::default();
    let app = Router::new()
        .route("/graphql", post(linear))
        .route("/rest/api/2/search/jql", get(jira_search))
        .route("/rest/api/2/search", get(jira_search))
        .route(
            "/rest/api/2/issue/{key}/transitions",
            get(jira_moves).post(jira_write),
        )
        .route("/rest/api/2/issue/{key}/comment", post(jira_write))
        .with_state(seen.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", l.local_addr().expect("addr"));
    tokio::spawn(async move { axum::serve(l, app).await });

    let keys = MemoryKeys::default();
    keys.set(&entry("linear"), "lin-key").expect("key");
    keys.set(&entry("jira"), "jira-key").expect("key");
    let mut trackers = Trackers {
        saved: Saved {
            linear: Some(LinearAt {
                url: Some(format!("{base}/graphql")),
            }),
            jira: Some(JiraAt {
                url: base.clone(),
                email: Some("me@example.invalid".into()),
            }),
        },
        keys: &keys,
    };
    let programs = Programs::default();
    let t = tempfile::tempdir().expect("tmp");
    {
        let i = Issues {
            programs: &programs,
            repo: t.path(),
            trackers: &trackers,
        };
        let mine = i.list(Tracker::Linear, None).await.expect("mine");
        assert_eq!(
            (mine[0].key.as_str(), mine[0].state.as_str()),
            ("ENG-1", "Todo")
        );
        assert_eq!(
            i.get(Tracker::Linear, "eng-1").await.expect("get").title,
            "Bug"
        );
        let e = i.get(Tracker::Linear, "ENG-9").await.expect_err("none");
        assert_eq!(e.kind, TroubleKind::NotFound);
        assert_eq!(
            i.states(Tracker::Linear, "ENG-1").await.expect("states"),
            ["Todo", "Done"]
        );
        i.move_to(Tracker::Linear, "ENG-1", "done")
            .await
            .expect("move");
        assert!(i.move_to(Tracker::Linear, "ENG-1", "Nope").await.is_err());
        i.comment(Tracker::Linear, "ENG-1", "hi \"there\"")
            .await
            .expect("comment");

        let j = i.list(Tracker::Jira, Some("a\"b")).await.expect("jira");
        assert_eq!(j[0].url, format!("{base}/browse/OPS-5"));
        i.move_to(Tracker::Jira, "ops-5", "Done")
            .await
            .expect("move");
        i.comment(Tracker::Jira, "OPS-5", "note")
            .await
            .expect("comment");
    }
    // A Jira Server: a token alone, and the older search.
    trackers.saved.jira = Some(JiraAt {
        url: base.clone(),
        email: None,
    });
    let i = Issues {
        programs: &programs,
        repo: t.path(),
        trackers: &trackers,
    };
    i.list(Tracker::Jira, None).await.expect("server");

    let seen = std::mem::take(&mut *seen.lock().expect("seen"));
    assert_eq!(seen[0].0, "lin-key");
    assert!(seen.iter().any(|(_, b)| b["variables"]["state"] == "s2"));
    assert!(
        seen.iter()
            .any(|(_, b)| b["variables"]["body"] == "hi \"there\"")
    );
    let q = seen
        .iter()
        .find(|(a, b)| a.starts_with("Basic ") && b["jql"].is_string())
        .expect("cloud search");
    assert!(q.1["jql"].as_str().expect("jql").contains(r#""a\"b""#));
    assert!(seen.iter().any(|(a, _)| a == "Bearer jira-key"));
    assert!(
        seen.iter()
            .any(|(k, b)| k == "OPS-5" && b["transition"]["id"] == "31")
    );

    // A key only goes to an https server, or this computer.
    trackers.saved.jira = Some(JiraAt {
        url: "http://jira.example.invalid".into(),
        email: None,
    });
    let i = Issues {
        programs: &programs,
        repo: t.path(),
        trackers: &trackers,
    };
    let e = i.list(Tracker::Jira, None).await.expect_err("http");
    assert!(e.message.contains("https"), "{e}");
}
