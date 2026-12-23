//! A webhook called at the project's relay starts its automation on the
//! user's computer, which checks the signature itself (ADR-052, O-H02).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

fn director(home: &Path, repo: &Path, token: &str, args: &[&str]) -> tokio::process::Command {
    let bin = std::env::var_os("DIRECTOR_TEST_BIN")
        .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from);
    let mut c = tokio::process::Command::new(bin);
    c.args(args)
        .current_dir(repo)
        .env("DIRECTOR_HOME", home)
        .env("DIRECTOR_RELAY_TOKEN", token)
        // From here, so that no test writes to the real keychain.
        .env("DIRECTOR_HOOK_ON_PUSH", "s3cret")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    c
}

async fn ok(mut c: tokio::process::Command) -> String {
    let o = c.output().await.expect("director");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn project_id(home: &Path) -> String {
    let dir = std::fs::read_dir(home.join("projects"))
        .expect("projects")
        .flatten()
        .next()
        .expect("a project")
        .path();
    let f = std::fs::read(dir.join("vcs").join("project.json")).expect("project.json");
    let v: Value = serde_json::from_slice(&f).expect("json");
    v["project_id"].as_str().expect("id").to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_at_the_relay_reaches_the_computer_and_only_a_signed_one_counts() {
    let t = tempfile::tempdir().expect("tmp");
    let (home, repo) = (t.path().join("home"), t.path().join("app"));
    std::fs::create_dir_all(&repo).expect("repo");
    std::fs::write(repo.join("a.txt"), "a").expect("file");
    let (relay, admin) = director_cloud::Relay::open(&t.path().join("relay")).expect("relay");
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", l.local_addr().expect("addr"));
    tokio::spawn(director_cloud::relay::serve(relay, l));

    ok(director(&home, &repo, "", &["versions", "init"])).await;
    let project = project_id(&home);
    let admin = admin.expect("admin");
    let token = director_cloud::relay::add_device_remote(&base, &admin, "laptop", &project)
        .await
        .expect("token");
    let run = |args: &[&str]| director(&home, &repo, &token, args);
    ok(run(&["cloud", "connect", "relay", &base])).await;
    ok(run(&[
        "automations",
        "add",
        "on-push",
        "--schedule",
        "webhook",
        "--task",
        "look",
        "--model",
        "nobody@openai-compatible/none",
    ]))
    .await;
    let v = ok(run(&["cloud", "hook", "--add=abc123", "--json"])).await;
    let url = serde_json::from_str::<Value>(&v).expect("json")["url"].clone();
    let url = url.as_str().expect("url").to_owned();
    // As `automations hook` does, without its keychain.
    let file = director_core::home::project_state_dir(&home, &repo).join("automations.json");
    let read =
        || -> Value { serde_json::from_slice(&std::fs::read(&file).expect("read")).expect("json") };
    let mut all = read();
    all[0]["hook"] = json!({ "id": "abc123", "url": url });
    std::fs::write(&file, all.to_string()).expect("write");

    // The computer is off: calls wait at the relay.
    let http = reqwest::Client::new();
    let call = |url: String, secret: &str, body: &'static str| {
        let s = director_tools::hmac_sha256_hex(secret.as_bytes(), body.as_bytes());
        let r = http.post(url).header("Linear-Signature", s).body(body);
        async move { r.send().await.expect("call").status().as_u16() }
    };
    assert_eq!(
        call(url.clone(), "wrong", "{\"n\":1}").await,
        202,
        "it cannot tell"
    );
    assert_eq!(
        call(url.replace("abc123", "nope"), "s3cret", "{}").await,
        404
    );
    let big: &'static str = Box::leak("x".repeat(300 * 1024).into_boxed_str());
    assert_eq!(call(url.clone(), "s3cret", big).await, 413);
    let other = http
        .get(format!("{base}/v1/list?prefix=p/{project}/hook-in/"))
        .send()
        .await
        .expect("list");
    assert_eq!(other.status().as_u16(), 401, "reading them needs a token");

    let _serve = run(&["serve", "--port", "0"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("serve");
    let wait = |what: &'static str| {
        let read = &read;
        async move {
            for _ in 0..240 {
                let a = read()[0].clone();
                let h = a["history"].as_array().cloned().unwrap_or_default();
                if h.iter().any(|o| o["what"] == what) {
                    return a;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            panic!("never {what}: {}", read());
        }
    };
    let a = wait("refused").await;
    assert_eq!(a["history"].as_array().map(Vec::len), Some(1), "{a}");
    // A signed one runs. Nobody serves its model, so the run then fails.
    assert_eq!(call(url, "s3cret", "{\"n\":2}").await, 202);
    let a = wait("failed").await;
    assert!(a["last"]["run_id"].is_string(), "{a}");
    // Read ones are gone from the relay.
    for _ in 0..120 {
        let v = ok(run(&["cloud", "hook-calls", "--json"])).await;
        if serde_json::from_str::<Value>(&v).expect("json")["calls"] == json!([]) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("calls stay at the relay");
}
