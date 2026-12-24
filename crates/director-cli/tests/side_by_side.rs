//! Agents side by side through `director serve` (ADR-054): each gets its own
//! workspace, and what collides is settled by the agent whose work it is,
//! told in its own terminal. The user's folder never holds a conflict.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

/// Stands in for `ssh`: an agent on a machine that says a word and waits.
fn install_far(bin: &Path) {
    if cfg!(windows) {
        let text = "@echo off\r\necho far-away\r\nset /p line=\r\n";
        std::fs::write(bin.join("far.cmd"), text).expect("write");
    } else {
        std::fs::write(bin.join("far"), "#!/bin/sh\necho far-away\nread -r line\n").expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(bin.join("far"), mode).expect("mode");
        }
    }
}

/// Settles a merge in `folder` whenever it is told anything, as an agent
/// would.
fn install(bin: &Path, folder: &str) {
    if cfg!(windows) {
        std::fs::write(
            bin.join("aider.cmd"),
            format!(
                "@echo off\r\ncd {folder}\r\n:more\r\nset line=\r\nset /p line=ready:\r\n\
                 if not defined line goto more\r\n\
                 git merge main\r\ncopy /y \"%SETTLED_9F2%\" list.txt\r\n\
                 git commit -qam both\r\ngoto more\r\n"
            ),
        )
        .expect("write");
    } else {
        let p = bin.join("aider");
        std::fs::write(
            &p,
            format!(
                "#!/bin/sh\ncd {folder}\nprintf 'ready:'\nwhile read -r line; do\n\
                 git merge main\ncp \"$SETTLED_9F2\" list.txt\ngit commit -qam both\ndone\n"
            ),
        )
        .expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("mode");
        }
    }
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

struct Api {
    base: String,
    token: String,
}

impl Api {
    async fn send(&self, path: &str, body: Option<Value>) -> (u16, Value) {
        let url = format!("{}{path}", self.base);
        let c = reqwest::Client::new();
        let r = match body {
            Some(b) => c.post(url).json(&b),
            None => c.get(url),
        };
        let r = r.bearer_auth(&self.token).send().await.expect("send");
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    async fn get(&self, path: &str) -> Value {
        let (code, v) = self.send(path, None).await;
        assert_eq!(code, 200, "{path}: {v}");
        v
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let (code, v) = self.send(path, Some(body)).await;
        assert!((200..300).contains(&code), "{path}: {v}");
        v
    }

    /// Lands `name` and returns how that ended.
    async fn land(&self, lanes: &str, name: &str) -> Value {
        self.post(&format!("{lanes}/{name}/land"), json!({})).await;
        for _ in 0..400 {
            let v = self.get(lanes).await;
            let step = v["landings"][name].clone();
            if !matches!(step["phase"].as_str(), Some("landing" | "asked")) {
                return step;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("{name} never landed");
    }
}

/// A terminal's text, read until `done` shows.
async fn shows(api: &Api, path: &str, done: &str) -> String {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
    let url = format!("{}{path}", api.base.replacen("http", "ws", 1));
    let mut req = url.into_client_request().expect("request");
    req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        format!("director.v1, director-token.{}", api.token)
            .parse()
            .expect("header"),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.expect("attach");
    let mut out = String::new();
    let r = tokio::time::timeout(Duration::from_secs(40), async {
        while !out.contains(done) {
            match ws.next().await {
                Some(Ok(Message::Binary(b))) => out.push_str(&String::from_utf8_lossy(&b)),
                Some(Ok(_)) => {}
                e => panic!("{e:?} after {out:?}"),
            }
        }
    })
    .await;
    assert!(r.is_ok(), "never saw {done:?} in {out:?}");
    out
}

/// A repository with `list.txt` in it.
fn new_repo(repo: &Path) {
    std::fs::create_dir_all(repo).expect("mkdir");
    std::fs::write(repo.join("list.txt"), "one\ntwo\nthree\n").expect("write");
    git(repo, &["init", "-q", "-b", "main"]);
    for (k, v) in [
        ("user.name", "t"),
        ("user.email", "t@example.invalid"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(repo, &["config", k, v]);
    }
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-qm", "first"]);
}

/// `director serve` with the agents in `bin`, until it is dropped.
async fn start(home: &Path, bin: PathBuf, settled: &Path) -> (tokio::process::Child, Api) {
    // For machines: whatever is asked of them, somebody is there.
    let ssh = bin.join(if cfg!(windows) { "far.cmd" } else { "far" });
    let mut path = vec![bin];
    path.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let child = tokio::process::Command::new(
        std::env::var_os("DIRECTOR_TEST_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into()),
    )
    .args(["serve", "--port", "0"])
    .env("DIRECTOR_HOME", home)
    .env("PATH", std::env::join_paths(path).expect("path"))
    .env("SETTLED_9F2", settled)
    .env("DIRECTOR_SSH", ssh)
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .kill_on_drop(true)
    .spawn()
    .expect("serve");
    let info = home.join("server").join("server.json");
    let mut port = None;
    for _ in 0..150 {
        port = std::fs::read(&info)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v["port"].as_u64());
        if port.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let api = Api {
        base: format!("http://127.0.0.1:{}/api/v1", port.expect("it serves")),
        token: std::fs::read_to_string(home.join("server").join("token")).expect("token"),
    };
    (child, api)
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_that_change_the_same_line_both_land_and_the_user_sees_no_conflict() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (home, repo, bin) = (
        tmp.path().join("home"),
        tmp.path().join("app"),
        tmp.path().join("bin"),
    );
    for d in [&home, &repo, &bin] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    install(&bin, ".");
    let settled = tmp.path().join("settled.txt");
    std::fs::write(&settled, "one\nTWO by both\nthree\n").expect("write");
    new_repo(&repo);
    let list = repo.join("list.txt");
    let (_serve, api) = start(&home, bin, &settled).await;
    let p = api.post("/projects", json!({"repo": repo})).await;
    let id = p["id"].as_str().expect("id").to_owned();
    let (terminals, lanes) = (
        format!("/projects/{id}/terminals"),
        format!("/projects/{id}/lanes"),
    );

    // Each agent in a folder of its own.
    let open = |prompt: &str| json!({"agent": "aider", "new_workspace": true, "prompt": prompt, "cols": 900, "rows": 30});
    let place =
        |t: &Value| PathBuf::from(t["created"]["workspace"]["path"].as_str().expect("path"));
    let a = api.post(&terminals, open("")).await;
    assert_eq!(a["place"], "aider-1", "{a}");
    std::fs::write(place(&a).join("list.txt"), "one\nTWO by a\nthree\n").expect("write");
    // The second is told what the first is changing.
    let b = api.post(&terminals, open("change the list")).await;
    assert_eq!(b["place"], "aider-2", "{b}");
    let b_id = b["id"].as_str().expect("id");
    let said = shows(
        &api,
        &format!("{terminals}/{b_id}/attach?after=0"),
        "aider-1: list.txt",
    )
    .await;
    assert!(said.contains("change the list"), "{said:?}");
    std::fs::write(place(&b).join("list.txt"), "one\nTWO by b\nthree\n").expect("write");

    let v = api.get(&lanes).await;
    let first = &v["lanes"][0];
    assert_eq!(first["meets"][0]["clash"], json!(["list.txt"]), "{v}");

    let step = api.land(&lanes, "aider-1").await;
    assert_eq!(step["phase"], "landed", "{step}");
    // The other collides now. Its agent settles that, and nobody else.
    let step = api.land(&lanes, "aider-2").await;
    assert_eq!(step["phase"], "landed", "{step}");
    // Only the agent writes this, and only when it is asked to settle.
    let text = std::fs::read_to_string(&list).expect("list");
    assert_eq!(text, "one\nTWO by both\nthree\n");

    // Without an agent to ask, the user is, and nothing in the project moved.
    let c = api
        .post(&lanes, json!({"name": "mine", "from": "HEAD~1"}))
        .await;
    let at = PathBuf::from(c["workspace"]["path"].as_str().expect("path"));
    git(&at, &["reset", "-q", "--hard", "main~2"]);
    std::fs::write(at.join("list.txt"), "one\nother\nthree\n").expect("write");
    let step = api.land(&lanes, "mine").await;
    assert_eq!(step["phase"], "clash", "{step}");
    assert!(
        step["prompt"]
            .as_str()
            .is_some_and(|p| p.contains("git merge main")),
        "{step}"
    );
    assert_eq!(std::fs::read_to_string(&list).expect("list"), text);
    let inbox = api.get("/inbox").await.to_string();
    assert!(inbox.contains("aider-2 landed"), "{inbox}");
    assert!(inbox.contains("mine has not landed"), "{inbox}");

    // A workspace in use stays.
    let gone = format!("{lanes}/aider-2/remove");
    let (code, v) = api.send(&gone, Some(json!({}))).await;
    assert_eq!(code, 409, "{v}");
    api.post(&format!("{terminals}/{b_id}/close"), json!({}))
        .await;
    let mut code = 0;
    for _ in 0..50 {
        code = api.send(&gone, Some(json!({}))).await.0;
        if code == 200 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(code, 200);
    let (code, v) = api
        .send(&format!("{lanes}/mine/remove"), Some(json!({})))
        .await;
    // Its work was committed, so that stays on its branch.
    assert_eq!((code, &v["branch_deleted"]), (200, &json!(false)), "{v}");
}

/// ADR-059: one agent works on two repositories at once, and what it did
/// lands in both, settled by itself where it collides.
#[tokio::test(flavor = "multi_thread")]
async fn one_agent_changes_two_repositories_in_one_task() {
    let tmp = tempfile::tempdir().expect("tmp");
    let at = |n: &str| tmp.path().join(n);
    let (home, app, other, bin) = (at("home"), at("app"), at("api"), at("bin"));
    for d in [&home, &bin] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    install(&bin, "api");
    std::fs::write(at("settled.txt"), "one\nTWO by both\nthree\n").expect("write");
    new_repo(&app);
    new_repo(&other);
    let (_serve, api) = start(&home, bin, &at("settled.txt")).await;
    let mut ids = Vec::new();
    for r in [&app, &other] {
        let p = api.post("/projects", json!({ "repo": r })).await;
        ids.push(p["id"].as_str().expect("id").to_owned());
    }
    let lanes = |n: usize| format!("/projects/{}/lanes", ids[n]);
    let terminals = format!("/projects/{}/terminals", ids[0]);
    let open = json!({ "agent": "aider", "together": [ids[1]], "cols": 200, "rows": 30 });
    let (code, v) = api.send(&terminals, Some(open.clone())).await;
    assert_eq!(code, 400, "only in a workspace: {v}");
    let mut open = open;
    open["new_workspace"] = json!(true);
    let t = api.post(&terminals, open).await;
    assert_eq!(t["place"], "aider-1", "{t}");
    let mine = PathBuf::from(t["created"]["workspace"]["path"].as_str().expect("path"));
    let shared = mine.parent().expect("shared").to_owned();
    for d in ["app", "api"] {
        std::fs::write(shared.join(d).join("list.txt"), "one\nTWO\nthree\n").expect("write");
    }

    // One piece of work, told of in both projects.
    let v = api.get(&lanes(0)).await;
    let l = &v["lanes"][0];
    assert_eq!(l["files"], json!(["list.txt", "api/list.txt"]), "{v}");
    assert_eq!(l["together"]["members"][1]["project"], ids[1].as_str());
    let v = api.get(&lanes(1)).await;
    assert_eq!(v["lanes"][0]["files"], json!(["list.txt"]), "{v}");
    // Review has both, and who to tell.
    let v = api
        .get(&format!("/projects/{}/git?workspace=aider-1", ids[1]))
        .await;
    assert_eq!(v["together"][0]["project"], ids[0].as_str(), "{v}");
    assert_eq!(v["together"][1]["folder"], "api", "{v}");
    assert!(v["agent"].is_string(), "{v}");
    let v = api.get(&format!("/projects/{}/git", ids[1])).await;
    assert_eq!(v["together"], json!([]), "{v}");
    assert_eq!(v["agent"], Value::Null, "{v}");
    // Saved as a group, it is there for each.
    let v = api
        .post("/groups", json!({ "name": "Both", "projects": ids }))
        .await;
    assert_eq!(v["projects"][1]["id"], ids[1].as_str(), "{v}");
    let (code, _) = api
        .send(
            "/groups",
            Some(json!({ "name": "One", "projects": [ids[0]] })),
        )
        .await;
    assert_eq!(code, 400);
    assert_eq!(api.get("/groups").await.as_array().map(Vec::len), Some(1));
    // Nor does it get the name of one that is there.
    api.post(&lanes(1), json!({ "name": "aider-2" })).await;
    let run = json!({ "task": "x", "agent": "claude", "workspace": "aider-1" });
    let (code, v) = api
        .send(&format!("/projects/{}/runs", ids[0]), Some(run))
        .await;
    assert_eq!(code, 400, "{v}");

    // Somebody else changed the same line of one of them.
    std::fs::write(other.join("list.txt"), "one\nTWO by others\nthree\n").expect("write");
    git(&other, &["commit", "-qam", "others"]);
    // Landed from the project that does not lead: it is the same work.
    let step = api.land(&lanes(1), "aider-1").await;
    assert_eq!(step["phase"], "landed", "{step}");
    assert!(
        step["detail"].as_str().is_some_and(|d| d.contains("api")),
        "{step}"
    );
    let read = |r: &Path| std::fs::read_to_string(r.join("list.txt")).expect("list");
    assert_eq!(read(&app), "one\nTWO\nthree\n");
    assert_eq!(read(&other), "one\nTWO by both\nthree\n");

    // It goes from both, once nobody works there.
    let gone = format!("{}/aider-1/remove", lanes(1));
    let (code, v) = api.send(&gone, Some(json!({}))).await;
    assert_eq!(code, 409, "{v}");
    let id = t["id"].as_str().expect("id");
    api.post(&format!("{terminals}/{id}/close"), json!({}))
        .await;
    let mut last = (0, Value::Null);
    for _ in 0..50 {
        last = api.send(&gone, Some(json!({}))).await;
        if last.0 == 200 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(last.0, 200, "{}", last.1);
    assert_eq!(api.get(&lanes(0)).await["lanes"], json!([]));
    assert!(!shared.exists());
}

/// A group is used from a terminal, and what is said of the work in any of
/// its repositories is one task for the agent that did it.
#[tokio::test(flavor = "multi_thread")]
async fn comments_on_two_repositories_go_to_the_agent_there() {
    let tmp = tempfile::tempdir().expect("tmp");
    let at = |n: &str| tmp.path().join(n);
    let (home, bin) = (at("home"), at("bin"));
    for d in [&home, &bin] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    install_far(&bin);
    let far = if cfg!(windows) { "far.cmd" } else { "far" };
    std::fs::rename(bin.join(far), bin.join(far.replace("far", "aider"))).expect("name");
    new_repo(&at("app"));
    new_repo(&at("api"));
    let director = |args: &[&str]| {
        let exe = std::env::var_os("DIRECTOR_TEST_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into());
        let o = std::process::Command::new(exe)
            .args(["workspace", "--repo"])
            .arg(at("app"))
            .args(args)
            .env("DIRECTOR_HOME", &home)
            .output()
            .expect("director");
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
        )
    };
    let other = at("api").display().to_string();
    assert!(director(&["group", "save", "Shop", "--with", &other]).0);
    assert!(director(&["group", "list"]).1.contains("Shop"));
    assert!(!director(&["new", "both", "--group", "Other"]).0);
    let (ok, said) = director(&["new", "both", "--group", "Shop"]);
    assert!(ok && said.contains("api"), "{said}");

    let (_serve, api) = start(&home, bin, &at("none")).await;
    let mut ids = Vec::new();
    for n in ["app", "api"] {
        let p = api.post("/projects", json!({ "repo": at(n) })).await;
        ids.push(p["id"].as_str().expect("id").to_owned());
    }
    assert_eq!(api.get("/groups").await[0]["gone"], 0);
    let send = format!("/projects/{}/lanes/both/comments", ids[1]);
    let (code, _) = api.send(&send, Some(json!({}))).await;
    assert_eq!(code, 400, "nothing was said");
    for (id, body) in ids.iter().zip(["say it plainly", "and here"]) {
        let c = json!({ "workspace": "both", "path": "list.txt", "line": 2, "body": body });
        api.post(&format!("/projects/{id}/comments"), c).await;
    }
    let (code, v) = api.send(&send, Some(json!({}))).await;
    assert_eq!(code, 400, "nobody is there: {v}");
    let open = json!({ "agent": "aider", "workspace": "both", "cols": 200, "rows": 40 });
    let terminals = format!("/projects/{}/terminals", ids[0]);
    let t = api.post(&terminals, open).await;
    let path = format!(
        "{terminals}/{}/attach?after=0",
        t["id"].as_str().expect("id")
    );
    shows(&api, &path, "far-away").await;
    let v = api.post(&send, json!({})).await;
    assert_eq!(v["comments"], 2, "{v}");
    shows(&api, &path, "Address these 2 review comments").await;
    for id in &ids {
        let left = api
            .get(&format!("/projects/{id}/comments?workspace=both"))
            .await;
        assert_eq!(left, json!([]));
    }
}

/// ADR-060: the dashboard has every agent of every project, here and on two
/// machines.
#[tokio::test(flavor = "multi_thread")]
async fn the_dashboard_lists_agents_here_and_on_two_machines() {
    let tmp = tempfile::tempdir().expect("tmp");
    let at = |n: &str| tmp.path().join(n);
    let (home, bin) = (at("home"), at("bin"));
    for d in [&home, &bin] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    install(&bin, ".");
    install_far(&bin);
    for name in ["one", "two"] {
        let o = std::process::Command::new(
            std::env::var_os("DIRECTOR_TEST_BIN")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into()),
        )
        .args(["host", "add", name, "ssh", "me@machine.example.invalid"])
        .env("DIRECTOR_HOME", &home)
        .output()
        .expect("director");
        assert!(o.status.success(), "{o:?}");
    }
    let (_serve, api) = start(&home, bin, &at("none")).await;
    let mut ids = Vec::new();
    for n in ["shop", "blog"] {
        new_repo(&at(n));
        let p = api.post("/projects", json!({ "repo": at(n) })).await;
        ids.push(p["id"].as_str().expect("id").to_owned());
    }
    assert_eq!(api.get("/agents/now").await, json!([]));
    for (project, host) in [(0, None), (0, Some("one")), (1, Some("two"))] {
        let open = json!({ "agent": "aider", "host": host, "cols": 80, "rows": 24 });
        api.post(&format!("/projects/{}/terminals", ids[project]), open)
            .await;
    }
    // A shell is no agent.
    let shell = json!({ "cols": 80, "rows": 24 });
    api.post(&format!("/projects/{}/terminals", ids[0]), shell)
        .await;
    let v = api.get("/agents/now").await;
    let mut seen: Vec<_> = v
        .as_array()
        .expect("list")
        .iter()
        .map(|a| {
            // Windows starts no batch file with such arguments, so there the
            // two on machines end at once. They are listed all the same.
            let ended = cfg!(windows) && a["host"].is_string();
            let fine = a["state"] == "working" || a["state"] == "done";
            assert!(fine || (ended && a["state"] == "needs_you"), "{a}");
            assert_eq!(a["name"], "Aider", "{a}");
            let of = |k: &str| a[k].as_str().unwrap_or("here").to_owned();
            (of("host"), of("project_name"))
        })
        .collect();
    seen.sort();
    let want = [("here", "shop"), ("one", "shop"), ("two", "blog")];
    assert_eq!(seen, want.map(|(a, b)| (a.to_owned(), b.to_owned())));
}
