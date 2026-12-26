//! Plugins through the command line and the API: the sample installs, its
//! page is served by a key alone and shut in, and a policy keeps them out.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};

fn sample() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    root.join("examples").join("plugins").join("leftovers")
}

fn command(home: &Path) -> std::process::Command {
    let bin = std::env::var_os("DIRECTOR_TEST_BIN")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into());
    let mut c = std::process::Command::new(bin);
    c.env("DIRECTOR_HOME", home).stdin(Stdio::null());
    c
}

fn run(home: &Path, args: &[&str]) -> Result<Value, String> {
    let o = command(home)
        .args(["plugins", "--json"])
        .args(args)
        .output()
        .expect("director");
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).into_owned());
    }
    Ok(serde_json::from_slice(&o.stdout).expect("json"))
}

#[test]
fn a_plugin_is_begun_released_and_listed() {
    let t = tempfile::tempdir().expect("tmp");
    let (home, repo) = (t.path().join("home"), t.path().join("repo"));
    let git = |args: &[&str]| {
        let o = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["-c", "user.name=a", "-c", "user.email=a@example.com"])
            .args(args)
            .output()
            .expect("git");
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    std::fs::create_dir_all(&repo).expect("dir");
    git(&["init", "--quiet"]);
    let at = |p: &str| repo.join(p).to_str().expect("utf-8").to_owned();
    for kind in ["view", "command", "theme"] {
        let dir = at(&format!("plugins/{kind}"));
        let m = run(&home, &["create", &dir, "--kind", kind, "--name", "Dusk"]).expect("create");
        assert_eq!((&m["id"], &m["name"]), (&json!(kind), &json!("Dusk")));
        run(&home, &["check", &dir]).expect("it is fine");
        run(&home, &["create", &dir]).expect_err("something is there");
    }
    let theme = at("plugins/theme");
    run(&home, &["release", &theme]).expect_err("nothing is committed");
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "one"]);
    let r = run(&home, &["release", &theme]).expect("release");
    assert_eq!(r["source"]["folder"], "plugins/theme");
    let added = run(&home, &["add", &theme, "--yes"]).expect("add");
    assert_eq!(added["digest"], r["release"]["digest"], "the same files");

    let file = at("director-catalog.json");
    let list = |more: Value| {
        let mut all = vec![json!({"id": "theme", "name": "Dusk", "source": r["source"],
            "description": "Violet accents", "releases": [r["release"]]})];
        all.extend(more.as_array().cloned().unwrap_or_default());
        json!({"name": "Acme", "plugins": all}).to_string()
    };
    std::fs::write(&file, list(json!([]))).expect("write");
    assert_eq!(run(&home, &["check", &at("")]).expect("fine")["plugins"], 1);
    std::fs::write(&file, list(json!([{"id": "x"}]))).expect("write");
    let e = run(&home, &["check", &file]).expect_err("a bad entry");
    assert!(e.contains("x: "), "{e}");

    let e = run(&home, &["catalog", "add", "http://x.example/a"]).expect_err("not encrypted");
    assert!(e.contains("https://"), "{e}");
    assert_eq!(run(&home, &["catalog"]).expect("none"), json!([]));
    let e = run(&home, &["add", "dusk", "--yes"]).expect_err("nobody lists it");
    assert!(e.contains("no catalog lists dusk"), "{e}");
    assert_eq!(run(&home, &["update"]).expect("nothing"), json!([]));
    assert_eq!(run(&home, &["newer"]).expect("newer")["newer"], "say");
    let n = run(&home, &["newer", "install"]).expect("choose");
    assert_eq!(n["newer"], "install");
    assert_eq!(run(&home, &["find", "violet"]).expect("find"), json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_adds_a_view_that_can_do_nothing_by_itself() {
    let t = tempfile::tempdir().expect("tmp");
    let home = t.path().join("home");
    let from = sample();
    let from = from.to_str().expect("utf-8");
    run(&home, &["check", from]).expect("the sample is fine");
    let e = run(&home, &["add", from]).expect_err("nobody agreed");
    assert!(e.contains("--yes"), "{e}");
    assert_eq!(run(&home, &[]).expect("list"), json!([]));
    let p = run(&home, &["add", from, "--yes"]).expect("add");
    assert_eq!((&p["id"], &p["on"]), (&json!("leftovers"), &json!(true)));
    assert_eq!(
        run(&home, &["update", "leftovers"]).expect("update")["same"],
        true
    );

    let mut server = tokio::process::Command::from({
        let mut c = command(&home);
        c.args(["serve", "--port", "0"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        c
    })
    .kill_on_drop(true)
    .spawn()
    .expect("serve");
    let info = home.join("server").join("server.json");
    let mut base = String::new();
    for _ in 0..200 {
        let read = std::fs::read(&info).ok();
        if let Some(v) = read.and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
            base = format!("http://127.0.0.1:{}/api/v1", v["port"]);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let token = std::fs::read_to_string(home.join("server").join("token")).expect("token");
    let http = reqwest::Client::new();
    let ask = async |path: &str, body: Option<Value>| {
        let url = format!("{base}{path}");
        let r = match body {
            Some(b) => http.post(url).json(&b),
            None => http.get(url),
        };
        let r = r.bearer_auth(token.trim()).send().await.expect("send");
        (r.status().as_u16(), r.json::<Value>().await.expect("json"))
    };
    let (_, all) = ask("/plugins", None).await;
    let key = all[0]["key"].as_str().expect("key").to_owned();
    let look = all[0]["looks"][0]["text"].as_str().expect("theme");
    assert!(look.contains("background"), "{look}");

    // Its pages need no token, only the key, and give nothing else.
    let page = async |path: &str| {
        let r = http.get(format!("{base}/plugin/{path}")).send().await;
        let r = r.expect("send");
        let policy = r.headers().get("content-security-policy").cloned();
        let policy = policy.map(|p| p.to_str().expect("text").to_owned());
        (r.status().as_u16(), policy, r.text().await.expect("text"))
    };
    let (code, policy, text) = page(&format!("{key}/index.html")).await;
    assert_eq!(code, 200);
    assert!(text.contains("director.js"), "{text}");
    let policy = policy.expect("a policy");
    for part in [
        "default-src 'none'",
        "sandbox allow-scripts",
        "form-action 'none'",
    ] {
        assert!(policy.contains(part), "{policy}");
    }
    assert!(!policy.contains("allow-same-origin"), "{policy}");
    let (code, _, text) = page(&format!("{key}/director.js")).await;
    assert_eq!(code, 200);
    assert!(text.contains("postMessage"));
    for path in [
        format!("{key}/no.html"),
        format!("{key}/..%2Fplugins.json"),
        format!("{key}/%2E%2E/plugins.json"),
        "leftovers/index.html".into(),
    ] {
        assert_ne!(page(&path).await.0, 200, "{path}");
    }

    // Off, the key is nothing any more, and on again it is another.
    let (code, _) = ask("/plugins/leftovers/on", Some(json!({"on": false}))).await;
    assert_eq!(code, 200);
    assert_eq!(page(&format!("{key}/index.html")).await.0, 404);
    ask("/plugins/leftovers/on", Some(json!({"on": true}))).await;
    let (_, all) = ask("/plugins", None).await;
    assert_ne!(all[0]["key"], json!(key));
    let (code, v) = ask("/plugins/look", Some(json!({"from": from}))).await;
    assert_eq!((code, &v["same"]), (200, &json!(true)));
    let (code, v) = ask("/plugins/add", Some(json!({"digest": "../x"}))).await;
    assert_eq!(code, 400, "{v}");
    server.kill().await.expect("stop");

    // The administrator's word counts.
    let policy = t.path().join("policy.json");
    std::fs::write(
        &policy,
        r#"{"plugins": false, "contact": "it@example.com"}"#,
    )
    .expect("write");
    let o = command(&home)
        .env("DIRECTOR_MANAGED_POLICY", &policy)
        .args(["plugins", "--json"])
        .output()
        .expect("director");
    let all: Value = serde_json::from_slice(&o.stdout).expect("json");
    assert_eq!(all[0]["on"], false, "{all}");
    let o = command(&home)
        .env("DIRECTOR_MANAGED_POLICY", &policy)
        .args(["plugins", "add", from, "--yes"])
        .output()
        .expect("director");
    let e = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success() && e.contains("it@example.com"), "{e}");

    run(&home, &["remove", "leftovers"]).expect("remove");
    assert_eq!(run(&home, &[]).expect("list"), json!([]));
}
