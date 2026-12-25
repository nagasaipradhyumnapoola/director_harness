//! A machine for one workspace, from the project's own commands (O-I01,
//! ADR-089): made, worked on, landed from, suspended and ended, through the
//! real binary and real git.
//!
//! This program also stands in for the provider the commands talk to and
//! for `ssh`, which is why it has a `main` of its own. A machine is a folder
//! that is the home of whoever reaches it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

/// Where the stand-in for `ssh` finds the machines.
const CLOUD: &str = "STAND_IN_CLOUD";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args
        .iter()
        .any(|a| a.starts_with("-oStrictHostKeyChecking"))
    {
        ssh(&args);
    }
    if args.get(1).is_some_and(|a| a == "--vm") {
        return vm(&args[2], Path::new(&args[3]));
    }
    if args.iter().any(|a| a == "--list") {
        println!("workspace_machines: test\n\n2 tests, 0 benchmarks");
        return;
    }
    // Each has folders of its own.
    let first = std::thread::spawn(a_workspace_has_a_machine_of_its_own);
    tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(the_app_makes_one_and_works_there());
    first.join().expect("the first story");
    println!("\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out");
}

/// `ssh … -- me@vm line`: the shell there runs the line, as a server does.
fn ssh(args: &[String]) -> ! {
    let cloud = PathBuf::from(std::env::var_os(CLOUD).expect("cloud"));
    let line = args.last().expect("a line");
    let target = &args[args.len() - 2];
    let vm = target.split('@').next_back().expect("a target");
    let home = cloud.join(vm);
    if !home.is_dir() || home.join("asleep").exists() {
        eprintln!("ssh: connect to host {vm} port 22: Connection refused");
        std::process::exit(255);
    }
    #[cfg(windows)]
    let mut c = {
        use std::os::windows::process::CommandExt as _;
        let mut c = Command::new("cmd.exe");
        c.raw_arg(format!("/c \"{line}\""));
        c
    };
    #[cfg(not(windows))]
    let mut c = {
        let mut c = Command::new("sh");
        c.arg("-c").arg(line);
        c
    };
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("DIRECTOR_") {
            c.env_remove(k);
        }
    }
    let end = c
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .current_dir(&home)
        .status()
        .expect("the shell");
    std::process::exit(end.code().unwrap_or(1))
}

/// What the project's commands do at their provider.
fn vm(action: &str, cloud: &Path) {
    let var = |n: &str| std::env::var(n).unwrap_or_default();
    let (workspace, id) = (var("DIRECTOR_WORKSPACE"), var("DIRECTOR_MACHINE_ID"));
    let reach = |name: &str| {
        let mut v = json!({ "ssh": format!("me@{name}"), "folder": "~/my shop", "id": name });
        if cfg!(windows) {
            v["windows"] = json!(true);
        }
        println!("{v}");
    };
    match action {
        "create" => {
            println!("making a machine for {workspace}");
            let name = format!("vm-{workspace}");
            std::fs::create_dir_all(cloud.join(&name)).expect("vm");
            reach(&name);
            println!("done");
        }
        "suspend" => std::fs::write(cloud.join(&id).join("asleep"), "").expect("asleep"),
        // It comes back somewhere else.
        "resume" => {
            let name = format!("{id}-again");
            std::fs::remove_file(cloud.join(&id).join("asleep")).expect("awake");
            std::fs::rename(cloud.join(&id), cloud.join(&name)).expect("move");
            reach(&name);
        }
        "destroy" if cloud.join("out-of-order").exists() => {
            eprintln!("the provider is out of order");
            std::process::exit(3);
        }
        "destroy" => std::fs::remove_dir_all(cloud.join(&id)).expect("gone"),
        _ => std::process::exit(2),
    }
}

struct Laptop {
    home: PathBuf,
    repo: PathBuf,
    cloud: PathBuf,
}

impl Laptop {
    fn run(&self, args: &[&str]) -> (bool, String) {
        let bin = std::env::var_os("DIRECTOR_TEST_BIN")
            .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from);
        let o = Command::new(bin)
            .arg("workspace")
            .args(args)
            .current_dir(&self.repo)
            .env("DIRECTOR_HOME", &self.home)
            .env("DIRECTOR_SSH", std::env::current_exe().expect("me"))
            .env(CLOUD, &self.cloud)
            .stdin(Stdio::null())
            .output()
            .expect("director");
        let mut said = String::from_utf8_lossy(&o.stdout).into_owned();
        if !o.status.success() {
            said.push_str(&String::from_utf8_lossy(&o.stderr));
        }
        (o.status.success(), said)
    }

    fn ok(&self, args: &[&str]) -> String {
        let (ok, said) = self.run(args);
        assert!(ok, "director workspace {args:?}: {said}");
        said
    }

    fn no(&self, args: &[&str]) -> String {
        let (ok, said) = self.run(args);
        assert!(!ok, "director workspace {args:?} went well: {said}");
        said
    }

    fn machine(&self, action: &str, workspace: &str) -> Value {
        let said = self.ok(&["machine", action, workspace, "--json"]);
        serde_json::from_str(&said).unwrap_or_else(|e| panic!("{e}: {said}"))
    }

    fn machines(&self) -> Vec<Value> {
        let said = self.ok(&["machine", "list", "--json"]);
        serde_json::from_str(&said).expect("json")
    }

    /// The workspace's folder here.
    fn folder(&self, name: &str) -> PathBuf {
        let all: Value = serde_json::from_str(&self.ok(&["list", "--json"])).expect("json");
        let mut all = all.as_array().expect("list").iter();
        let its = all.rfind(|w| w["name"] == name);
        its.expect("workspace")["path"]
            .as_str()
            .expect("path")
            .into()
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args(["-c", "user.name=Ann", "-c", "user.email=ann@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "git {args:?}: {err}");
    String::from_utf8_lossy(&o.stdout).trim().to_owned()
}

fn write(dir: &Path, file: &str, text: &str) {
    let p = dir.join(file);
    std::fs::create_dir_all(p.parent().expect("dir")).expect("dir");
    std::fs::write(p, text).expect("write");
}

/// Without the line ends Git for Windows may write.
fn read(dir: &Path, file: &str) -> String {
    let text = std::fs::read_to_string(dir.join(file));
    text.unwrap_or_else(|e| format!("<{e}>")).replace('\r', "")
}

fn head(dir: &Path) -> String {
    git(dir, &["rev-parse", "HEAD"])
}

/// A project with a recipe that nobody has read yet.
fn project(root: &Path) -> Laptop {
    let l = Laptop {
        home: root.join("home"),
        repo: root.join("my shop"),
        cloud: root.join("the cloud"),
    };
    for d in [&l.repo, &l.cloud] {
        std::fs::create_dir_all(d).expect("dir");
    }
    git(&l.repo, &["init", "-q", "-b", "main"]);
    git(&l.repo, &["config", "user.name", "Ann"]);
    git(&l.repo, &["config", "user.email", "ann@example.com"]);
    let me = std::env::current_exe().expect("me");
    let command = |a: &str| format!("\"{}\" --vm {a} \"{}\"", me.display(), l.cloud.display());
    write(
        &l.repo,
        ".director/workspace.toml",
        &format!(
            "setup = [\"echo ready> made.txt\"]\n\n[[machines]]\nname = \"sandbox\"\ncreate = '{}'\nsuspend = '{}'\nresume = '{}'\n\
             destroy = '{}'\n",
            command("create"),
            command("suspend"),
            command("resume"),
            command("destroy")
        ),
    );
    write(&l.repo, "cart.txt", "apples\n");
    write(&l.repo, "old.txt", "old\n");
    git(&l.repo, &["add", "-A"]);
    git(&l.repo, &["commit", "-q", "-m", "start"]);
    l
}

fn a_workspace_has_a_machine_of_its_own() {
    let tmp = tempfile::tempdir().expect("tmp");
    let l = project(tmp.path());

    // Nothing of the project runs before the user has read it.
    let said = l.no(&["new", "one", "--machine", "sandbox"]);
    assert!(said.contains("trust"), "{said}");
    assert!(std::fs::read_dir(&l.cloud).expect("cloud").next().is_none());
    let all: Value = serde_json::from_str(&l.ok(&["list", "--json"])).expect("json");
    assert_eq!(all, json!([]));
    assert!(l.ok(&["trust", "--yes"]).contains("Machine sandbox"));

    let made: Value =
        serde_json::from_str(&l.ok(&["new", "one", "--machine", "sandbox", "--json"]))
            .expect("json");
    assert_eq!(made["machine"]["phase"], "ready", "{made}");
    assert_eq!(made["machine"]["id"], "vm-one", "{made}");
    let (here, there) = (l.folder("one"), l.cloud.join("vm-one").join("my shop"));
    assert_eq!(read(&there, "cart.txt"), "apples\n");
    assert_eq!(read(&there, "made.txt").trim(), "ready");
    assert_eq!(head(&there), head(&here));
    assert_eq!(
        git(&there, &["branch", "--show-current"]),
        git(&here, &["branch", "--show-current"])
    );
    assert!(
        l.no(&["machine", "create", "one", "sandbox"])
            .contains("already")
    );

    what_its_agent_does_comes_here(&l, &here, &there);
    it_lands_from_here(&l, &here, &there);
    what_collides_is_settled_there(&l);
    it_sleeps_and_comes_back_elsewhere(&l);
    what_is_not_committed_goes_along(&l);
    it_ends_with_its_workspace(&l);
}

fn what_is_not_committed_goes_along(l: &Laptop) {
    l.ok(&["new", "three"]);
    let here = l.folder("three");
    write(&here, "draft.txt", "a draft\n");
    write(&here, "cart.txt", "changed\n");
    l.ok(&["machine", "create", "three", "sandbox"]);
    let there = l.cloud.join("vm-three").join("my shop");
    assert_eq!(read(&there, "draft.txt"), "a draft\n");
    assert_eq!(read(&there, "cart.txt"), "changed\n");
    assert_eq!(head(&there), head(&here));
    write(&there, "draft.txt", "a better draft\n");
    l.machine("get", "three");
    assert_eq!(read(&here, "draft.txt"), "a better draft\n");

    // Gone at its provider: nothing can end it, so it is forgotten.
    std::fs::remove_dir_all(l.cloud.join("vm-three")).expect("gone");
    l.no(&["machine", "destroy", "three", "--force"]);
    l.ok(&["machine", "forget", "three"]);
    assert!(!l.machines().iter().any(|m| m["workspace"] == "three"));
    assert_eq!(read(&here, "draft.txt"), "a better draft\n");
    l.ok(&["remove", "three", "--force"]);
}

fn what_its_agent_does_comes_here(l: &Laptop, here: &Path, there: &Path) {
    write(there, "cart.txt", "apples\npears\n");
    git(there, &["commit", "-q", "-am", "pears"]);
    write(there, "src/new file.txt", "not committed\n");
    write(there, "passing.txt", "for a moment\n");
    std::fs::remove_file(there.join("old.txt")).expect("remove");
    l.machine("get", "one");
    assert_eq!(head(here), head(there));
    assert_eq!(read(here, "cart.txt"), "apples\npears\n");
    assert_eq!(read(here, "src/new file.txt"), "not committed\n");
    assert!(!here.join("old.txt").exists());
    assert!(here.join("passing.txt").exists());

    // A second time brings only what is new, also what is gone.
    std::fs::remove_file(there.join("passing.txt")).expect("remove");
    l.machine("get", "one");
    assert!(!here.join("passing.txt").exists());
    let before = head(here);
    l.machine("get", "one");
    assert_eq!(head(here), before);

    // Two hands on one thing: said, and nothing is overwritten.
    write(here, "cart.txt", "mine\n");
    let said = l.no(&["machine", "get", "one"]);
    assert!(said.contains("changed on this computer"), "{said}");
    assert_eq!(read(here, "cart.txt"), "mine\n");
    write(here, "cart.txt", "apples\npears\n");
    l.machine("get", "one");
}

fn it_lands_from_here(l: &Laptop, here: &Path, there: &Path) {
    // Other work landed meanwhile, elsewhere in the project.
    write(&l.repo, "readme.txt", "hello\n");
    git(&l.repo, &["add", "-A"]);
    git(&l.repo, &["commit", "-q", "-m", "readme"]);
    let said = l.ok(&["land", "one"]);
    assert!(said.contains("landed on main"), "{said}");
    assert_eq!(read(&l.repo, "cart.txt"), "apples\npears\n");
    assert_eq!(read(&l.repo, "src/new file.txt"), "not committed\n");
    assert!(!l.repo.join("old.txt").exists());
    // The machine goes on from what became of it.
    assert_eq!(head(there), head(here));
    assert_eq!(read(there, "readme.txt"), "hello\n");
    assert_eq!(git(there, &["status", "--porcelain"]), "");
    assert_eq!(git(there, &["rev-parse", "main"]), head(&l.repo));

    // Its agent went on while something was committed here: both stay.
    write(here, "here.txt", "from here\n");
    git(here, &["add", "-A"]);
    git(here, &["commit", "-q", "-m", "here"]);
    write(there, "there.txt", "from there\n");
    l.machine("put", "one");
    assert_eq!(head(there), head(here));
    assert_eq!(read(there, "here.txt"), "from here\n");
    assert_eq!(read(there, "there.txt"), "from there\n");
    l.machine("get", "one");
    assert_eq!(read(here, "there.txt"), "from there\n");
    l.ok(&["land", "one"]);
    assert_eq!(read(&l.repo, "there.txt"), "from there\n");
}

fn what_collides_is_settled_there(l: &Laptop) {
    l.ok(&["new", "two", "--machine", "sandbox"]);
    let there = l.cloud.join("vm-two").join("my shop");
    write(&there, "cart.txt", "apples\nplums\n");
    write(&l.repo, "cart.txt", "apples\nfigs\n");
    git(&l.repo, &["commit", "-q", "-am", "figs"]);
    let said = l.no(&["land", "two"]);
    assert!(said.contains("git merge main"), "{said}");
    assert_eq!(read(&l.repo, "cart.txt"), "apples\nfigs\n");
    // What it is told to do, it can do there.
    let o = Command::new("git")
        .args(["merge", "main"])
        .current_dir(&there)
        .output()
        .expect("git");
    let said = String::from_utf8_lossy(&o.stdout);
    assert!(!o.status.success() && said.contains("CONFLICT"), "{o:?}");
    let said = l.no(&["machine", "get", "two"]);
    assert!(said.contains("middle of a merge"), "{said}");
    write(&there, "cart.txt", "apples\nfigs\nplums\n");
    git(&there, &["commit", "-q", "-am", "both"]);
    l.ok(&["land", "two"]);
    assert_eq!(read(&l.repo, "cart.txt"), "apples\nfigs\nplums\n");
}

fn it_sleeps_and_comes_back_elsewhere(l: &Laptop) {
    let there = l.cloud.join("vm-two").join("my shop");
    write(&there, "late.txt", "late\n");
    assert_eq!(l.machine("suspend", "two")["phase"], "suspended");
    assert_eq!(read(&l.folder("two"), "late.txt"), "late\n");
    assert!(l.no(&["land", "two"]).contains("suspended"));
    let r = l.machine("resume", "two");
    assert_eq!(
        (&r["phase"], &r["id"]),
        (&json!("ready"), &json!("vm-two-again"))
    );
    let there = l.cloud.join("vm-two-again").join("my shop");
    write(&there, "late.txt", "later\n");
    l.machine("get", "two");
    assert_eq!(read(&l.folder("two"), "late.txt"), "later\n");
}

fn it_ends_with_its_workspace(l: &Laptop) {
    // What is nowhere else keeps both.
    assert!(!l.no(&["remove", "two"]).is_empty());
    assert!(l.cloud.join("vm-two-again").exists());

    // A machine that could not be ended is not forgotten: it costs money.
    let broken = l.cloud.join("out-of-order");
    std::fs::write(&broken, "").expect("write");
    let said = l.no(&["remove", "one"]);
    assert!(said.contains("out of order"), "{said}");
    let one = l.machines();
    let one = one.iter().find(|m| m["workspace"] == "one").expect("one");
    assert_eq!(one["phase"], "failed", "{one}");
    std::fs::remove_file(&broken).expect("remove");
    l.ok(&["machine", "destroy", "one"]);
    assert!(!l.cloud.join("vm-one").exists());

    l.ok(&["land", "two"]);
    l.ok(&["remove", "two"]);
    assert_eq!(std::fs::read_dir(&l.cloud).expect("cloud").count(), 0);
    assert!(l.machines().is_empty());
    let hosts: Value =
        serde_json::from_slice(&std::fs::read(l.home.join("hosts.json")).expect("hosts"))
            .expect("json");
    assert_eq!(hosts["hosts"], json!([]));
    assert_eq!(git(&l.repo, &["for-each-ref", "refs/director"]), "");
}

/// `director serve`, which the app talks to.
struct Api {
    http: reqwest::Client,
    base: String,
    token: String,
    server: std::process::Child,
}

impl Drop for Api {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

impl Api {
    async fn start(l: &Laptop) -> Self {
        let bin = std::env::var_os("DIRECTOR_TEST_BIN")
            .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from);
        // Nothing of whoever runs the test is read or written.
        let own = l.home.join("user");
        std::fs::create_dir_all(&own).expect("dir");
        let mut c = Command::new(bin);
        c.args(["serve", "--port", "0"]);
        for v in [
            "HOME",
            "USERPROFILE",
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
            "GEMINI_CLI_HOME",
        ] {
            c.env(v, &own);
        }
        let server = c
            .env("DIRECTOR_HOME", &l.home)
            .env("DIRECTOR_SSH", std::env::current_exe().expect("me"))
            .env(CLOUD, &l.cloud)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .expect("serve");
        let mut a = Self {
            http: reqwest::Client::new(),
            base: String::new(),
            token: String::new(),
            server,
        };
        let at = l.home.join("server");
        for _ in 0..200 {
            let r = std::fs::read(at.join("server.json")).unwrap_or_default();
            if let Ok(r) = serde_json::from_slice::<Value>(&r) {
                a.base = format!("http://127.0.0.1:{}/api/v1", r["port"]);
                a.token = std::fs::read_to_string(at.join("token")).expect("token");
                return a;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the server did not start");
    }

    async fn call(&self, path: &str, body: Option<Value>) -> (u16, Value) {
        let url = format!("{}{path}", self.base);
        let r = match body {
            Some(b) => self.http.post(url).json(&b),
            None => self.http.get(url),
        };
        let r = r.bearer_auth(self.token.trim()).send().await;
        let r = r.expect("request");
        let code = r.status().as_u16();
        (code, r.json().await.unwrap_or(Value::Null))
    }

    async fn ok(&self, path: &str, body: Option<Value>) -> Value {
        let (code, v) = self.call(path, body).await;
        assert_eq!(code, 200, "{path}: {v}");
        v
    }

    /// Asks until `good` says so of the answer.
    async fn until(&self, path: &str, good: impl Fn(&Value) -> bool) -> Value {
        let mut last = Value::Null;
        for _ in 0..600 {
            last = self.ok(path, None).await;
            if good(&last) {
                return last;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("{path}: {last:#}");
    }
}

async fn the_app_makes_one_and_works_there() {
    let tmp = tempfile::tempdir().expect("tmp");
    let l = project(tmp.path());
    let a = Api::start(&l).await;
    let p = a.ok("/projects", Some(json!({ "repo": l.repo }))).await;
    let at = format!("/projects/{}", p["id"].as_str().expect("id"));
    let (terminals, lanes) = (format!("{at}/terminals"), format!("{at}/lanes"));
    let new = json!({"new_workspace": true, "machine": "sandbox", "cols": 80, "rows": 24});

    let (code, v) = a.call(&terminals, Some(new.clone())).await;
    assert_eq!(code, 400, "{v}");
    assert!(v.to_string().contains("not trusted"), "{v}");
    l.ok(&["trust", "--yes"]);

    // It answers at once, and the workspace shows how its machine comes.
    let v = a.ok(&terminals, Some(new)).await;
    let name = v["place"].as_str().expect("place").to_owned();
    assert!(v["id"].is_null(), "{v}");
    let phase = |v: &Value| v["machines"][0]["phase"].as_str().map(str::to_owned);
    let v = a
        .until(&lanes, |v| phase(v).as_deref() == Some("ready"))
        .await;
    assert_eq!(v["machines"][0]["workspace"], *name, "{v}");
    let host = v["machines"][0]["host"].clone();
    let v = a
        .until(&terminals, |v| v.as_array().is_some_and(|t| !t.is_empty()))
        .await;
    assert_eq!((&v[0]["host"], &v[0]["place"]), (&host, &json!(name)));
    let shell = v[0]["id"].as_str().expect("id").to_owned();

    // Two would work on one thing in two places.
    let chat = json!({"agent": "claude", "workspace": name});
    let (code, v) = a.call(&format!("{at}/chats"), Some(chat)).await;
    assert_ne!(code, 200, "{v}");

    // What happens there is seen here, and lands from here.
    let there = l.cloud.join(format!("vm-{name}")).join("my shop");
    write(&there, "cart.txt", "apples\nfigs\n");
    let machine = format!("{lanes}/{name}/machine");
    a.ok(&format!("{machine}/get"), Some(json!({}))).await;
    let v = a.ok(&lanes, None).await;
    assert!(
        v["lanes"][0]["files"].to_string().contains("cart.txt"),
        "{v}"
    );
    a.ok(&format!("{lanes}/{name}/land"), Some(json!({}))).await;
    let step = |v: &Value| v["landings"][&name]["phase"].as_str().map(str::to_owned);
    let v = a
        .until(&lanes, |v| step(v).is_some_and(|s| s != "landing"))
        .await;
    assert_eq!(step(&v).as_deref(), Some("landed"), "{v:#}");
    assert_eq!(read(&l.repo, "cart.txt"), "apples\nfigs\n");
    assert_eq!(head(&there), head(&l.folder(&name)));

    // It is not stopped under somebody.
    let (code, v) = a.call(&format!("{machine}/suspend"), Some(json!({}))).await;
    assert_eq!(code, 409, "{v}");
    let close = format!("{terminals}/{shell}/close");
    a.ok(&close, Some(json!({}))).await;
    a.until(&terminals, |v| {
        let all = v.as_array().expect("list");
        all.iter().all(|t| t["running"] == false)
    })
    .await;
    a.ok(&format!("{machine}/suspend"), Some(json!({}))).await;
    let again = json!({"workspace": name, "cols": 80, "rows": 24});
    let (code, v) = a.call(&terminals, Some(again.clone())).await;
    assert_eq!(code, 409, "{v}");
    a.ok(&format!("{machine}/resume"), Some(json!({}))).await;
    let v = a.ok(&terminals, Some(again)).await;
    assert_eq!(v["host"], host, "{v}");
    let close = format!("{terminals}/{}/close", v["id"].as_str().expect("id"));
    a.ok(&close, Some(json!({}))).await;

    // It ends with its workspace.
    let gone = Some(json!({"force": true}));
    a.ok(&format!("{lanes}/{name}/remove"), gone).await;
    let v = a.ok(&lanes, None).await;
    assert_eq!((&v["lanes"], &v["machines"]), (&json!([]), &json!([])));
    assert_eq!(std::fs::read_dir(&l.cloud).expect("cloud").count(), 0);
}
