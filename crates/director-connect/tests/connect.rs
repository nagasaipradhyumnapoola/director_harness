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
use director_connect::landing::{Landing, Lanes};
use director_connect::look::{OnLine, Verdict};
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
    // Who wrote what: the commit before, and what is not committed yet.
    sh(&app, &["commit", "-qm", "two | in a row", "--", "x.txt"]);
    write(&app, "x.txt", "new\ntwo\nlast\n");
    let b = git.blame("x.txt").await.expect("blame");
    let who: Vec<_> = b
        .iter()
        .map(|b| (b.line, b.lines, b.commit.is_some(), b.summary.as_str()))
        .collect();
    assert_eq!(
        who,
        [
            (1, 1, false, ""),
            (2, 1, true, "two | in a row"),
            (3, 1, false, "")
        ]
    );
    assert!(b[1].at.is_some() && !b[1].by.is_empty() && b[0].at.is_none());
    assert!(git.blame("new.txt").await.is_err(), "git does not know it");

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
             if \"%~4\"==\"-\" findstr \"^\" >>\"%~dp0given.txt\"\r\n\
             if \"%~6\"==\"-\" findstr \"^\" >>\"%~dp0given.txt\"\r\n\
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
             if [ \"$4\" = - ] || [ \"$6\" = - ]; then cat >> \"$d/given.txt\"; echo >> \"$d/given.txt\"; fi\n\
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
    assert!(!calls(&bin).contains("--state=all"));
    assert_eq!(f.latest().await.expect("latest").len(), 2);
    assert!(calls(&bin).contains("--state=all"), "merged ones too");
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
        &json!({"items": [{"id": "PVTI_1", "title": "Card", "status": "Doing", "content": {"url": "u"}}]})
            .to_string(),
    );
    let c = f.cards("@me", 1).await.expect("cards").remove(0);
    assert_eq!((c.id.as_str(), c.status.as_str()), ("PVTI_1", "Doing"));
    write(
        &bin,
        "project_field-list.json",
        &json!({"fields": [{"id": "F0", "name": "Title"}, {"id": "F1", "name": "Status",
            "options": [{"id": "o1", "name": "Doing"}, {"id": "o2", "name": "All done"}]}]})
        .to_string(),
    );
    write(&bin, "project_view.json", r#"{"id": "PVT_1"}"#);
    let (field, columns) = f.columns("@me", 1).await.expect("columns");
    assert_eq!(
        (field.as_str(), columns[1].name.as_str()),
        ("F1", "All done")
    );
    f.move_card("@me", 1, "PVTI_1", "all done")
        .await
        .expect("move");
    let moved = "project item-edit --id PVTI_1 --project-id PVT_1 --field-id F1 --single-select-option-id o2";
    assert!(calls(&bin).contains(moved));
    assert!(f.move_card("@me", 1, "PVTI_1", "Nope").await.is_err());
    assert!(f.move_card("@me", 1, "--web", "Doing").await.is_err());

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
async fn a_pull_request_is_looked_through_and_reviewed() {
    let t = tempfile::tempdir().expect("tmp");
    let repo = t.path().join("repo");
    new_repo(&repo);
    let bin = t.path().join("bin");
    let programs = Programs {
        gh: Some(stand_in(&bin)),
        ..Programs::on_path()
    };
    let f = Forge::of(&programs, &repo, Some(Host::GitHub));
    let f = f.await.expect("github");
    let view = json!({"number": 7, "title": "Add x", "state": "OPEN", "headRefName": "x",
                      "baseRefName": "main", "headRefOid": "abc123", "id": "PR_1"});
    write(&bin, "pr_view.json", &view.to_string());
    let patch = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-one\n+two\n";
    write(&bin, "pr_diff.json", patch);
    let about = json!({"data": {"repository": {"pullRequest": {
        "id": "PR_1", "headRefOid": "abc123", "viewerDidAuthor": false,
        "viewerLatestReview": {"state": "CHANGES_REQUESTED"},
        "files": {"nodes": [
            {"path": "a.txt", "additions": 1, "deletions": 1, "viewerViewedState": "VIEWED"},
            {"path": "b.txt", "additions": 0, "deletions": 0, "viewerViewedState": "DISMISSED"}
        ], "pageInfo": {"hasNextPage": false, "endCursor": "x"}}}}}});
    write(&bin, "api_graphql.json", &about.to_string());
    let l = f.look(7).await.expect("look");
    assert_eq!(
        (l.commit.as_str(), l.mine, l.more),
        ("abc123", false, false)
    );
    assert_eq!(l.said.as_deref(), Some("changes requested"));
    let seen: Vec<_> = l.files.iter().map(|f| f.viewed).collect();
    assert_eq!(seen, [Some(true), Some(false)], "it changed since");
    assert!(l.patch.contains("+two"));

    let on = |body: &str| OnLine {
        path: "a.txt".into(),
        line: 1,
        old: false,
        body: body.into(),
    };
    let why = [on("why")];
    let e = f.review(7, "abc123", Verdict::RequestChanges, " ", &why);
    assert!(e.await.is_err(), "it needs words");
    let e = f.review(7, "abc123", Verdict::Comment, "", &[]).await;
    assert!(e.is_err(), "it says nothing");
    let e = f.review(7, "def456", Verdict::Approve, "", &[]).await;
    let e = e.expect_err("not the newest");
    assert!(e.to_string().contains("New commits came"), "{e}");
    assert!(!calls(&bin).contains("/reviews"), "nothing was sent");
    f.review(
        7,
        "abc123",
        Verdict::RequestChanges,
        "No \"x\" & y",
        &[on("why")],
    )
    .await
    .expect("review");
    f.viewed(7, "b.txt", true).await.expect("viewed");
    let c = calls(&bin);
    let to = "api --method POST repos/{owner}/{repo}/pulls/7/reviews --input -";
    assert!(c.contains(to), "{c}");
    let given = std::fs::read_to_string(bin.join("given.txt")).expect("given");
    let sent: Vec<Value> = given
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    assert_eq!(
        sent[0],
        json!({"commit_id": "abc123", "event": "REQUEST_CHANGES", "body": "No \"x\" & y",
               "comments": [{"path": "a.txt", "line": 1, "side": "RIGHT", "body": "why"}]})
    );
    let v = &sent[1]["variables"];
    assert_eq!(v, &json!({"id": "PR_1", "path": "b.txt"}));
    assert!(sent[1]["query"].to_string().contains("{ markFileAsViewed("));

    // The service itself searches, and a number is that one.
    write(&bin, "pr_list.json", "[]");
    write(&bin, "issue_list.json", "[]");
    assert!(f.search("old thing").await.expect("search").is_empty());
    assert_eq!(f.search("#7").await.expect("one")[0].number, 7);
    assert!(f.issues(Some("a bug")).await.expect("issues").is_empty());
    let c = calls(&bin);
    assert!(c.contains("--state=all --search=old thing"), "{c}");
    assert!(c.contains("--state=all --search=a bug"), "{c}");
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

    f.review(4, "abc123", Verdict::Approve, "Fine", &[])
        .await
        .expect("approve");
    let c = calls(&bin);
    assert!(c.contains("merge_requests/4/approve?sha=abc123"), "{c}");
    assert!(c.contains("mr note 4 --message=Fine"), "{c}");
    let no = f.review(4, "abc123", Verdict::RequestChanges, "No", &[]);
    assert!(no.await.is_err(), "only on its page");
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
    let data = if q.contains("comments(") {
        let c = |at: &str, body: &str| {
            json!({"body": body, "createdAt": at, "user": {"id": "u1", "displayName": "Ann"},
                "issue": {"identifier": "ENG-1"}})
        };
        json!({"comments": {"nodes": [
            c("2026-01-02T00:00:02.000Z", "/scoutx not this one"),
            c("2026-01-02T00:00:01.000Z", "/scout what is this?")]}})
    } else if q.contains("issueUpdate") {
        json!({"issueUpdate": {"success": true}})
    } else if q.contains("commentCreate") {
        json!({"commentCreate": {"success": true}})
    } else if q.contains("workflowStates") {
        let s = |name: &str, of: &str, at: f64| json!({"name": name, "type": of, "position": at});
        json!({"workflowStates": {"nodes": [s("Done", "completed", 0.0), s("Review", "started", 2.0),
            s("Doing", "started", 1.0), s("Todo", "unstarted", 9.0), s("Done", "completed", 0.0)]}})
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
        .route(
            "/rest/api/2/status",
            get(async || {
                let s = |n: &str, c: &str| json!({"name": n, "statusCategory": {"key": c}});
                Json(json!([
                    s("Done", "done"),
                    s("Open", "new"),
                    s("Busy", "indeterminate")
                ]))
            }),
        )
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
            google: None,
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
        let way = i.columns(Tracker::Linear).await.expect("columns");
        assert_eq!(way, ["Todo", "Doing", "Review", "Done"]);
        let way = i.columns(Tracker::Jira).await.expect("columns");
        assert_eq!(way, ["Open", "Busy", "Done"]);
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

/// A bot reads comments that call it by name, once, and not its own answer.
#[tokio::test]
async fn a_bot_is_called_in_a_comment_and_answers_there() {
    use director_connect::channels::{Cursor, Line};
    use director_core::bots::{Channel, Service};

    let seen: Seen = Arc::default();
    let app = Router::new()
        .route("/graphql", post(linear))
        .with_state(seen.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", l.local_addr().expect("addr"));
    tokio::spawn(async move { axum::serve(l, app).await });

    let t = tempfile::tempdir().expect("tmp");
    let (home, repo, bin) = (
        t.path().join("home"),
        t.path().join("repo"),
        t.path().join("bin"),
    );
    new_repo(&repo);
    sh(
        &repo,
        &["remote", "add", "origin", "https://github.com/a/b.git"],
    );
    let programs = Programs {
        gh: Some(stand_in(&bin)),
        ..Programs::on_path()
    };
    let keys = MemoryKeys::default();
    let channel = |service| Channel {
        service,
        chats: Vec::new(),
        url: None,
    };

    let at = channel(Service::Github);
    let line = Line::open(&home, &keys, &programs, "p", &repo, "scout", &at, None).expect("line");
    assert_eq!(line.hello().await.expect("github").1, "/scout");
    let mut seen_to = Cursor::default();
    assert!(line.read(&mut seen_to).await.expect("first").is_empty());
    let comment = |id: u64, kind: &str, body: &str| {
        json!({"id": id, "created_at": "2099-01-01T00:00:00Z", "body": body,
            "user": {"login": "ann", "type": kind},
            "issue_url": "https://api.github.com/repos/a/b/issues/7"})
    };
    let answer = "**scout**, a Director bot:\n\n/scout again";
    let all = json!([
        comment(1, "User", "/scout  look at this\nplease"),
        comment(2, "Bot", "/scout loop"),
        comment(3, "User", answer),
        comment(4, "User", "ask /scout about it"),
    ]);
    write(&bin, "api_--method.json", &all.to_string());
    let said = line.read(&mut seen_to).await.expect("read");
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(
        (said[0].who.as_str(), said[0].text.as_str()),
        ("github:ann", "look at this\nplease")
    );
    assert!(line.read(&mut seen_to).await.expect("again").is_empty());
    line.send(&said[0].reply_to, "Fine, @ann", &[])
        .await
        .expect("send");
    assert!(calls(&bin).contains("issue comment 7 --body-file -"));

    std::fs::create_dir_all(&home).expect("home");
    let saved = json!({"linear": {"url": format!("{base}/graphql")}});
    write(&home, "connections.json", &saved.to_string());
    keys.set(&entry("linear"), "lin-key").expect("key");
    let at = channel(Service::Linear);
    let line = Line::open(&home, &keys, &programs, "p", &repo, "scout", &at, None).expect("line");
    let mut seen_to = Cursor::default();
    assert!(line.read(&mut seen_to).await.expect("first").is_empty());
    let said = line.read(&mut seen_to).await.expect("read");
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0].who, "linear:u1");
    assert_eq!(seen_to.read["since"], "2026-01-02T00:00:02.000Z");
    line.send(&said[0].reply_to, "Fine, @ann", &[])
        .await
        .expect("send");
    let sent = seen.lock().expect("seen");
    let body = sent.last().expect("sent").1["variables"]["body"].clone();
    let body = body.as_str().expect("body");
    assert!(body.starts_with("**scout**, a Director bot:"), "{body}");
    assert!(!body.contains("@ann"), "nobody is notified: {body}");

    // Without a key it says how to give it one, and a bad one goes nowhere.
    let at = channel(Service::Telegram);
    let open = |key| Line::open(&home, &keys, &programs, "p", &repo, "scout", &at, key);
    let e = open(None).err().expect("no key");
    assert_eq!(e.kind, TroubleKind::NotSignedIn);
    assert!(open(Some("12:a/../b")).is_err());
}

/// ADR-054: work of agents side by side lands one after another; what
/// collides changes nothing in the project and goes back to its agent.
#[tokio::test]
async fn work_side_by_side_lands_and_never_leaves_a_conflict() {
    use director_core::worktrees;
    let t = tempfile::tempdir().expect("tmp");
    let (home, repo) = (t.path().join("home"), t.path().join("repo"));
    new_repo(&repo);
    write(&repo, "list.txt", "one\ntwo\nthree\n");
    write(&repo, "far.txt", "1\n2\n3\n4\n5\n6\n7\n8\n9\n");
    std::fs::create_dir_all(repo.join(".director")).expect("dir");
    // Fails while a file called `broken` is there.
    let check = if cfg!(windows) {
        "if exist broken exit 1"
    } else {
        "! test -e broken"
    };
    let cfg = format!("checks = [\"{check}\"]\ncopy = [\"local.txt\"]\nshare = [\"packages\"]\n");
    write(&repo, "local.txt", "mine\n");
    std::fs::create_dir_all(repo.join("packages")).expect("dir");
    write(&repo, "packages/p.txt", "p\n");
    write(&repo, ".git/info/exclude", "local.txt\npackages/\n");
    write(&repo, worktrees::FILE, &cfg);
    sh(&repo, &["add", "-A"]);
    sh(&repo, &["commit", "-qm", "first"]);
    worktrees::trust(&home, &repo, &cfg).expect("trust");
    let mut at = Vec::new();
    // Tests that were started in a sandbox may follow no links.
    let mut links = true;
    for n in ["a", "b", "c"] {
        let w = worktrees::create(&home, &repo, n, None).await.expect(n);
        links &= !w.setup.iter().any(|r| r.output.contains("follow links"));
        at.push(w.workspace.path);
    }
    let programs = Programs::on_path();
    let lanes = Lanes {
        programs: &programs,
        home: &home,
        repo: &repo,
    };
    let read = |d: &Path, f: &str| std::fs::read_to_string(d.join(f)).unwrap_or_default();

    // Three at once: a and b on the same line, a and c on far ones.
    write(&at[0], "list.txt", "one\nTWO by a\nthree\n");
    write(&at[0], "far.txt", "A\n2\n3\n4\n5\n6\n7\n8\n9\n");
    write(&at[1], "list.txt", "one\nTWO by b\nthree\n");
    write(&at[1], "new b.txt", "b\n");
    write(&at[2], "far.txt", "1\n2\n3\n4\n5\n6\n7\n8\nC\n");
    let all = lanes.look().await.expect("look");
    let of = |n: &str| all.iter().find(|l| l.name == n).expect("lane");
    assert_eq!(of("b").files, ["list.txt", "new b.txt"]);
    assert!(of("b").unsaved && of("b").clash.is_empty());
    let met = |n: &str, with: &str| {
        let m = of(n).meets.iter().find(|m| m.with == with);
        m.map(|m| (m.files.clone(), m.clash.clone()))
    };
    let one = |f: &str| vec![f.to_owned()];
    assert_eq!(met("a", "b"), Some((one("list.txt"), one("list.txt"))));
    assert_eq!(met("c", "a"), Some((one("far.txt"), vec![])), "merges");
    assert_eq!(met("b", "c"), None);
    // What the project gave a workspace is not its agent's work, even where
    // git does not ignore it: a link is no folder to `packages/`.
    assert!(at[2].join("local.txt").exists());
    assert_eq!(at[2].join("packages/p.txt").exists(), links);
    assert_eq!(of("c").files, ["far.txt"]);
    // Looking changed nothing: not the files, not what is staged.
    let git = Git {
        programs: &programs,
        repo: &at[1],
    };
    let st = git.status().await.expect("status");
    assert!(st.changes.iter().all(|c| c.staged.is_none()), "{st:?}");
    assert_eq!(st.ahead + st.behind, 0);

    // The first lands, and the far change after it, merged.
    let r = lanes.land("a", Some("Two, by a")).await.expect("land");
    assert!(
        matches!(&r, Landing::Landed { branch, files, checks_skipped: false, .. }
            if branch == "main" && files.len() == 2),
        "{r:?}"
    );
    let r = lanes.land("c", None).await.expect("land");
    assert!(matches!(r, Landing::Landed { .. }), "{r:?}");
    assert_eq!(read(&repo, "far.txt"), "A\n2\n3\n4\n5\n6\n7\n8\nC\n");
    assert_eq!(
        lanes.land("c", None).await.expect("again"),
        Landing::Nothing
    );

    let newest = lanes.newest("b").await.expect("newest");
    // The same line: nothing changes, and its agent is told what to do.
    let before = (
        read(&repo, "list.txt"),
        lanes.head("b").await.expect("head"),
    );
    let r = lanes.land("b", None).await.expect("land");
    let Landing::Clash { files, prompt } = r else {
        panic!("{r:?}")
    };
    assert_eq!(files, ["list.txt"]);
    assert!(prompt.contains("git merge main"), "{prompt}");
    assert_eq!(read(&repo, "list.txt"), before.0);
    assert!(!read(&at[1], "list.txt").contains("<<<<"));
    assert_eq!(lanes.ready("b", &newest).await.expect("ready"), None);
    // As the agent does it.
    let _ = std::process::Command::new("git")
        .arg("-C")
        .arg(&at[1])
        .args(["merge", "main"])
        .output();
    assert_eq!(
        lanes.ready("b", &newest).await.expect("ready"),
        None,
        "half done"
    );
    lanes
        .land("b", None)
        .await
        .expect_err("in the middle of it");
    write(&at[1], "list.txt", "one\nTWO by a and b\nthree\n");
    sh(&at[1], &["commit", "-qam", "both"]);
    assert!(lanes.ready("b", &newest).await.expect("ready").is_some());

    // A check that fails keeps it out.
    write(&at[1], "broken", "x\n");
    let r = lanes.land("b", None).await.expect("land");
    assert!(
        matches!(&r, Landing::Failed { prompt, .. } if prompt.contains("repair")),
        "{r:?}"
    );
    assert!(!repo.join("new b.txt").exists());
    std::fs::remove_file(at[1].join("broken")).expect("repair");

    // The user's own unfinished change is never written over.
    write(&repo, "list.txt", "mine, not committed\n");
    let e = lanes.land("b", None).await.expect_err("in the way");
    assert!(e.to_string().contains("list.txt"), "{e}");
    assert_eq!(read(&repo, "list.txt"), "mine, not committed\n");
    sh(&repo, &["checkout", "-q", "--", "list.txt"]);
    let r = lanes.land("b", None).await.expect("land");
    assert!(matches!(r, Landing::Landed { .. }), "{r:?}");
    assert_eq!(read(&repo, "list.txt"), "one\nTWO by a and b\nthree\n");
    assert_eq!(read(&repo, "new b.txt"), "b\n");

    // A secret left lying there is not taken along.
    write(&at[2], ".env", "KEY=1\n");
    let e = lanes.land("c", None).await.expect_err("a secret");
    assert!(e.to_string().contains(".env"), "{e}");
    // Nor is a program run that the repository names for merging.
    std::fs::remove_file(at[2].join(".env")).expect("rm");
    write(&at[2], "far.txt", "x\n");
    let ran = t.path().join("ran");
    let evil = format!("echo x > '{}'", ran.to_string_lossy().replace('\\', "/"));
    sh(&repo, &["config", "merge.evil.driver", &evil]);
    write(&at[2], ".gitattributes", "* merge=evil\n");
    let l = lanes.look().await.expect("look");
    let c = l.iter().find(|l| l.name == "c").expect("c");
    assert!(
        c.trouble.as_deref().is_some_and(|t| t.contains("evil")),
        "{c:?}"
    );
    lanes.land("c", None).await.expect_err("names a program");
    assert!(!ran.exists());
}

/// ADR-059: one task over two repositories lands in both or in neither.
#[tokio::test]
async fn a_change_across_two_repositories_lands_in_both_or_in_neither() {
    use director_core::{together, worktrees};
    let t = tempfile::tempdir().expect("tmp");
    let home = t.path().join("home");
    let (app, api) = (t.path().join("app"), t.path().join("api"));
    let check = if cfg!(windows) {
        "if exist broken exit 1"
    } else {
        "! test -e broken"
    };
    for r in [&app, &api] {
        new_repo(r);
        write(r, "list.txt", "one\ntwo\nthree\n");
        std::fs::create_dir_all(r.join(".director")).expect("dir");
        let cfg = format!("checks = [\"{check}\"]\n");
        write(r, worktrees::FILE, &cfg);
        sh(r, &["add", "-A"]);
        sh(r, &["commit", "-qm", "first"]);
        worktrees::trust(&home, r, &cfg).expect("trust");
    }
    let repos = [app.clone(), api.clone()];
    let (task, _) = together::create(&home, "pay", &repos).await.expect("made");
    let at: Vec<PathBuf> = task.members.iter().map(|m| task.path(&home, m)).collect();
    let programs = Programs::on_path();
    let lanes = |repo| Lanes {
        programs: &programs,
        home: &home,
        repo,
    };
    let (lead, other) = (lanes(&app), lanes(&api));
    let read = |d: &Path| std::fs::read_to_string(d.join("list.txt")).unwrap_or_default();
    let old = "one\ntwo\nthree\n";
    assert_eq!(
        lead.land("pay", None).await.expect("land"),
        Landing::Nothing
    );
    for d in &at {
        write(d, "list.txt", "one\nTWO\nthree\n");
    }
    let l = lead.look().await.expect("look").remove(0);
    assert_eq!(l.files, ["list.txt", "api/list.txt"]);
    let l = other.look().await.expect("look").remove(0);
    assert_eq!(l.files, ["list.txt"]);
    assert_eq!(l.together.as_ref(), Some(&task));

    // A check that fails in one keeps it out of both.
    write(&at[1], "broken", "x\n");
    let r = lead.land("pay", None).await.expect("land");
    let Landing::Failed { prompt, .. } = r else {
        panic!("{r:?}")
    };
    assert!(prompt.contains("in the folder `api`"), "{prompt}");
    assert_eq!((read(&app), read(&api)), (old.into(), old.into()));
    std::fs::remove_file(at[1].join("broken")).expect("repair");

    // So does what the user has not committed in one, and what collides.
    write(&api, "list.txt", "mine\n");
    lead.land("pay", None).await.expect_err("in the way");
    assert_eq!(read(&app), old);
    write(&api, "list.txt", "one\nTWO by others\nthree\n");
    sh(&api, &["commit", "-qam", "others"]);
    let newest = lead.newest("pay").await.expect("newest");
    let r = other.land("pay", None).await.expect("land");
    let Landing::Clash { files, prompt } = r else {
        panic!("{r:?}")
    };
    assert_eq!(files, ["list.txt"]);
    assert!(prompt.contains("in the folder `api`"), "{prompt}");
    assert_eq!(read(&app), old);
    assert_eq!(lead.ready("pay", &newest).await.expect("ready"), None);
    let _ = std::process::Command::new("git")
        .arg("-C")
        .arg(&at[1])
        .args(["merge", "main"])
        .output();
    write(&at[1], "list.txt", "one\nTWO by all\nthree\n");
    sh(&at[1], &["commit", "-qam", "both"]);
    assert!(lead.ready("pay", &newest).await.expect("ready").is_some());

    // One that git refuses at the last moment takes the other one back.
    write(&api, ".git/info/exclude", "new.txt\n");
    write(&api, "new.txt", "mine, and git knows nothing of it\n");
    write(&at[1], "new.txt", "theirs\n");
    sh(&at[1], &["add", "-f", "new.txt"]);
    sh(&at[1], &["commit", "-qm", "new"]);
    let before = [&app, &api].map(|r| read(r));
    lead.land("pay", None).await.expect_err("in the way");
    assert_eq!([&app, &api].map(|r| read(r)), before);
    std::fs::remove_file(api.join("new.txt")).expect("rm");

    // What lies outside both is said, not lost: it stays where it is.
    let loose = at[1].parent().expect("folder").join("notes.md");
    std::fs::write(&loose, "notes\n").expect("write");
    let r = lead.land("pay", Some("Pay")).await.expect("land");
    assert!(
        matches!(&r, Landing::Landed { also, files, beside, .. }
            if also == &["api"] && beside == &["notes.md"] && files.contains(&"api/new.txt".to_owned())),
        "{r:?}"
    );
    assert_eq!(read(&app), "one\nTWO\nthree\n");
    assert_eq!(read(&api), "one\nTWO by all\nthree\n");
    other.put_away("pay").await.expect_err("notes.md is there");
    std::fs::remove_file(&loose).expect("rm");
    other.put_away("pay").await.expect("away");
    assert!(lead.look().await.expect("look").is_empty());
}
