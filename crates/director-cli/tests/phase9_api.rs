//! What the desktop app does with the cloud, through the real `director
//! serve`: connect storage, see and push a version, refuse a secret, catch
//! up, choose when to sync, and manage machines at a stand-in provider.
//!
//! No keychain is touched: folder storage needs no secret, and the
//! provider's token comes from the environment.

use std::path::PathBuf;

use axum::{Router, routing::get};
use serde_json::{Value, json};

fn director_bin() -> PathBuf {
    std::env::var_os("DIRECTOR_TEST_BIN")
        .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from)
}

struct Api {
    base: String,
    token: String,
    http: reqwest::Client,
    _child: tokio::process::Child,
}

impl Api {
    async fn start(home: &std::path::Path, env: &[(&str, &str)]) -> Self {
        let child = tokio::process::Command::new(director_bin())
            .args(["serve", "--port", "0"])
            .env("DIRECTOR_HOME", home)
            .env_remove("HCLOUD_TOKEN")
            .env_remove("DIGITALOCEAN_TOKEN")
            .envs(env.iter().copied())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("serve");
        let info = home.join("server").join("server.json");
        for _ in 0..200 {
            if let Some(v) = std::fs::read(&info)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            {
                return Self {
                    base: format!("http://127.0.0.1:{}/api/v1", v["port"]),
                    token: std::fs::read_to_string(home.join("server").join("token"))
                        .expect("token"),
                    http: reqwest::Client::new(),
                    _child: child,
                };
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("the server did not start");
    }

    async fn send(&self, r: reqwest::RequestBuilder) -> (u16, Value) {
        let r = r.bearer_auth(&self.token).send().await.expect("request");
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    async fn get(&self, path: &str) -> (u16, Value) {
        self.send(self.http.get(format!("{}{path}", self.base)))
            .await
    }

    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        self.send(self.http.post(format!("{}{path}", self.base)).json(&body))
            .await
    }

    async fn ok(&self, path: &str, body: Value) -> Value {
        let (code, v) = self.post(path, body).await;
        assert_eq!(code, 200, "{path}: {v}");
        v
    }

    async fn project(&self, repo: &std::path::Path) -> String {
        std::fs::create_dir_all(repo).expect("repo");
        self.ok("/projects", json!({ "repo": repo })).await["id"]
            .as_str()
            .expect("id")
            .to_owned()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_app_connects_pushes_and_catches_up() {
    let tmp = tempfile::tempdir().expect("tmp");
    let repo = tmp.path().join("app");
    let api = Api::start(&tmp.path().join("home"), &[]).await;
    let id = api.project(&repo).await;
    std::fs::write(repo.join("main.rs"), "fn main() {}\n").expect("write");
    let cloud = format!("/projects/{id}/cloud");

    let (code, v) = api.get(&cloud).await;
    assert_eq!((code, &v["connected"]), (200, &json!(false)), "{v}");
    // A name that looks like an option stays a value, and a relative folder
    // is refused rather than made wherever the server runs.
    let (code, v) = api
        .post(
            &format!("{cloud}/connect"),
            json!({"kind": "folder", "path": "--help"}),
        )
        .await;
    assert_eq!(code, 400, "{v}");

    let storage = tmp.path().join("storage");
    api.ok(
        &format!("{cloud}/connect"),
        json!({"kind": "folder", "path": storage}),
    )
    .await;
    let (_, v) = api.get(&cloud).await;
    assert_eq!(v["status"]["relation"], "cloud empty", "{v}");
    assert_eq!(v["config"]["sync"], "manual", "{v}");

    // A secret stops the push, by name, until the user allows that file.
    std::fs::write(repo.join(".env"), "KEY=1\n").expect("write");
    let (code, v) = api.post(&format!("{cloud}/push"), json!({})).await;
    let said = v["error"].as_str().unwrap_or_default().to_owned();
    assert!(code == 422 && said.contains(".env"), "{code} {v}");
    let (_, v) = api.get(&format!("{cloud}/plan")).await;
    assert_eq!(v["secrets"], json!([".env"]), "{v}");
    std::fs::remove_file(repo.join(".env")).expect("remove");
    // It is still in the version that was saved, which would go up too.
    let (code, v) = api.post(&format!("{cloud}/push"), json!({})).await;
    let said = v["error"].as_str().unwrap_or_default().to_owned();
    assert!(code == 422 && said.contains("earlier versions"), "{v}");
    let pushed = api
        .ok(
            &format!("{cloud}/push"),
            json!({"message": "--json", "without_history": true}),
        )
        .await;
    assert!(pushed["uploaded"].as_u64() > Some(0), "{pushed}");

    // Another device joins with the code, changes a file and pushes.
    let code = api.ok(&format!("{cloud}/invite"), json!({})).await["code"]
        .as_str()
        .expect("code")
        .to_owned();
    let other = tmp.path().join("other");
    for (args, file) in [
        (vec!["join", &code, "--device", "other"], None),
        (vec!["push"], Some("extra.rs")),
    ] {
        if let Some(f) = file {
            std::fs::write(other.join(f), "// more\n").expect("write");
        }
        let out = tokio::process::Command::new(director_bin())
            .arg("cloud")
            .args(&args)
            .arg("--repo")
            .arg(&other)
            .env("DIRECTOR_HOME", tmp.path().join("other-home"))
            .output()
            .await
            .expect("director");
        assert!(out.status.success(), "{out:?}");
    }
    let (_, v) = api.get(&cloud).await;
    assert_eq!(v["status"]["relation"], "behind", "{v}");
    let up = api.ok(&format!("{cloud}/catch-up"), json!({})).await;
    assert_eq!(up["up_to_date"], false, "{up}");
    assert!(repo.join("extra.rs").is_file());

    // Work for remote compute.
    let q = api
        .ok(
            &format!("{cloud}/jobs"),
            json!({"task": "--task-file=/etc/passwd"}),
        )
        .await;
    assert!(q["id"].is_string(), "{q}");
    let (_, jobs) = api.get(&format!("{cloud}/jobs")).await;
    assert_eq!(
        jobs[0]["job"]["objective"], "--task-file=/etc/passwd",
        "{jobs}"
    );

    // Intervals are opt-in, bounded, and go back to manual.
    let sync = format!("{cloud}/sync");
    let (code, _) = api.post(&sync, json!({"every_minutes": 1})).await;
    assert_eq!(code, 422);
    api.ok(&sync, json!({"every_minutes": 15})).await;
    let (_, v) = api.get(&cloud).await;
    assert_eq!(v["config"]["every_minutes"], 15, "{v}");
    // A version the cloud does not have yet.
    std::fs::write(repo.join("main.rs"), "fn main() { run() }\n").expect("write");
    let out = tokio::process::Command::new(director_bin())
        .args(["versions", "checkpoint", "--repo"])
        .arg(&repo)
        .env("DIRECTOR_HOME", tmp.path().join("home"))
        .output()
        .await
        .expect("director");
    assert!(out.status.success(), "{out:?}");
    let both = json!({"every_minutes": 15, "after_verified": true});
    assert_eq!(api.post(&sync, both).await.0, 422);
    api.ok(&sync, json!({"after_verified": true})).await;

    // A verified version its run could not send is sent by the server, and
    // the app sees how that went.
    let (_, v) = api.get(&cloud).await;
    assert_eq!(v["config"]["sync"], "verified", "{v}");
    assert!(v["last_auto_push"].is_null(), "{v}");
    let local = v["status"]["local_version"].clone();
    assert_ne!(local, v["status"]["cloud_version"], "{v}");
    let ago = chrono::Utc::now() - chrono::Duration::hours(1);
    std::fs::write(
        tmp.path()
            .join("home/projects")
            .join(&id)
            .join("cloud/verified.json"),
        json!({"version": local, "at": ago, "automatic": true,
            "tried": {"at": ago, "ok": false, "message": "away"}})
        .to_string(),
    )
    .expect("write");
    let mut v = Value::Null;
    for _ in 0..90 {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        (_, v) = api.get(&cloud).await;
        if v["last_auto_push"]["ok"] == true {
            break;
        }
    }
    assert_eq!(v["last_auto_push"]["ok"], true, "{v}");
    assert_eq!(v["status"]["cloud_version"], local, "{v}");

    api.ok(&sync, json!({"every_minutes": null})).await;
    let (_, v) = api.get(&cloud).await;
    assert_eq!(v["config"]["sync"], "manual", "{v}");

    // Storage that is away is shown, and the project keeps working.
    std::fs::rename(&storage, tmp.path().join("unplugged")).expect("rename");
    std::fs::write(&storage, "not a folder").expect("write");
    let (code, v) = api.get(&cloud).await;
    assert_eq!(code, 200, "{v}");
    assert!(v["error"].is_string() && v["connected"] == true, "{v}");
    api.ok(&format!("{cloud}/disconnect"), json!({})).await;
    let (_, v) = api.get(&cloud).await;
    assert_eq!(v["connected"], false, "{v}");
}

/// While the server runs, machines are deleted at the time the user chose,
/// first those whose time came while it did not.
#[tokio::test(flavor = "multi_thread")]
async fn a_machine_is_deleted_at_its_time_by_the_server() {
    use std::sync::{Arc, Mutex};
    let tmp = tempfile::tempdir().expect("tmp");
    let home = tmp.path().join("home");
    let labels = |names: &[&str]| -> Arc<Mutex<Vec<String>>> {
        Arc::new(Mutex::new(names.iter().map(|n| (*n).to_owned()).collect()))
    };
    let there = labels(&["l-over", "l-later", "l-busy"]);
    let (t1, t2) = (there.clone(), there.clone());
    let app = Router::new()
        .route(
            "/servers",
            get(
                move |axum::extract::Query(q): axum::extract::Query<
                    std::collections::BTreeMap<String, String>,
                >| async move {
                    let want = q["label_selector"]
                        .trim_start_matches("director=")
                        .to_owned();
                    let t = t1.lock().expect("lock");
                    let found = t.iter().position(|l| *l == want);
                    axum::Json(json!({"servers": found.map(|i| json!({
                        "id": i, "status": "running"})).into_iter().collect::<Vec<_>>()}))
                },
            ),
        )
        .route(
            "/servers/{id}",
            axum::routing::delete(
                move |axum::extract::Path(i): axum::extract::Path<usize>| async move {
                    t2.lock().expect("lock")[i] = "deleted".into();
                    axum::http::StatusCode::NO_CONTENT
                },
            ),
        );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}", l.local_addr().expect("addr"));
    tokio::spawn(async move { axum::serve(l, app).await.expect("provider") });

    // None of them was ever set up, so no work can be there; the busy one
    // was requested just now, so it may be about to be.
    let now = chrono::Utc::now();
    let ago = |h: i64| (now - chrono::Duration::hours(h)).to_rfc3339();
    let machine = |name: &str, requested: i64, ends: i64| {
        json!({"name": name, "label": format!("l-{name}"), "id": null, "address": null,
            "requested_at": ago(requested), "deleted_at": null, "ends": {"at": ago(ends)},
            "offer": {"provider": "hetzner", "size": "cx23", "region": "fsn1", "cpus": 2,
                "memory_mb": 4096, "disk_gb": 40, "arch": "x86_64",
                "price": {"hourly": 0.01, "monthly": 5.0, "currency": "EUR"}}})
    };
    std::fs::create_dir_all(&home).expect("home");
    std::fs::write(
        home.join("machines.json"),
        json!({"machines": [
            machine("over", 50, 2), machine("later", 50, -2), machine("busy", 0, 0)]})
        .to_string(),
    )
    .expect("write");

    let api = Api::start(
        &home,
        &[("DIRECTOR_COMPUTE_API", &url), ("HCLOUD_TOKEN", "t")],
    )
    .await;
    let mut list = Value::Null;
    for _ in 0..60 {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        (_, list) = api.get("/machines").await;
        if list[2]["note"].is_string() {
            break;
        }
    }
    assert!(list[0]["deleted_at"].is_string(), "{list}");
    assert!(
        list[1]["deleted_at"].is_null() && list[1]["note"].is_null(),
        "{list}"
    );
    assert!(list[2]["deleted_at"].is_null(), "{list}");
    assert!(
        list[2]["note"]
            .as_str()
            .expect("note")
            .contains("being set up"),
        "{list}"
    );
    assert_eq!(
        *there.lock().expect("lock"),
        ["deleted", "l-later", "l-busy"]
    );

    // The app sets and clears the time.
    let at = now + chrono::Duration::hours(30);
    let set = "/machines/later/schedule";
    api.ok(set, json!({"delete_at": at, "anyway": true})).await;
    let (_, list) = api.get("/machines").await;
    assert_eq!(list[1]["delete_anyway"], true, "{list}");
    assert!(list[1]["delete_at"].is_string(), "{list}");
    let (code, v) = api.post(set, json!({"delete_at": ago(1)})).await;
    assert_eq!(code, 422, "{v}");
    api.ok(set, json!({"delete_at": null})).await;
    let (_, list) = api.get("/machines").await;
    assert!(list[1]["delete_at"].is_null(), "{list}");
    let (code, _) = api
        .post("/machines/over/schedule", json!({"delete_at": at}))
        .await;
    assert_eq!(code, 422, "it is gone");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_app_spends_nothing_that_was_not_accepted() {
    let tmp = tempfile::tempdir().expect("tmp");
    let price = |h: &str, m: &str| {
        json!([{"location": "fsn1", "price_hourly": {"gross": h},
            "price_monthly": {"gross": m}}])
    };
    let pricing = json!({"pricing": {"currency": "EUR",
        "primary_ips": [{"type": "ipv4", "prices": price("0.001", "0.60")}]}});
    let types = json!({"server_types": [{"name": "cx23", "cores": 2, "memory": 4,
        "disk": 40, "architecture": "x86", "prices": price("0.01", "5.00"),
        "locations": [{"name": "fsn1", "available": true, "deprecation": null}]}]});
    let created = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = created.clone();
    let app = Router::new()
        .route("/pricing", get(|| async { axum::Json(pricing) }))
        .route("/server_types", get(|| async { axum::Json(types) }))
        .route(
            "/servers",
            axum::routing::post(move || async move {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                axum::http::StatusCode::INTERNAL_SERVER_ERROR
            }),
        );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}", l.local_addr().expect("addr"));
    tokio::spawn(async move { axum::serve(l, app).await.expect("provider") });

    let api = Api::start(
        &tmp.path().join("home"),
        &[("DIRECTOR_COMPUTE_API", &url), ("HCLOUD_TOKEN", "t")],
    )
    .await;
    let (code, list) = api.get("/cloud/catalog").await;
    assert_eq!(code, 200, "{list}");
    assert!(list.as_array().is_some_and(|l| l.len() > 5), "{list}");
    let (_, sizes) = api
        .get("/machines/sizes?provider=hetzner&min_memory_gb=4")
        .await;
    assert_eq!(sizes[0]["price"]["monthly"], 5.6, "{sizes}");
    let (code, costs) = api.get("/costs").await;
    assert_eq!(code, 200, "{costs}");
    assert_eq!(costs["totals"], json!([]), "nothing was spent yet: {costs}");
    let price = |price: Value| json!({"model": "openai/small", "price": price});
    let set = price(json!({"input": 1.5, "output": 6, "cached": 0.1}));
    assert_eq!(api.post("/prices", set).await.0, 200);
    let (_, costs) = api.get("/costs").await;
    let kept = &costs["prices"][0];
    assert_eq!(kept["model"], "openai/small", "{costs}");
    assert_eq!(kept["cached_input_per_mtok"], 0.1, "{costs}");
    for (model, input) in [("openai/small", -1.0), ("--remove", 1.0), ("nope/x", 1.0)] {
        let bad = json!({"model": model, "price": {"input": input, "output": 1}});
        let (code, v) = api.post("/prices", bad).await;
        assert_ne!(code, 200, "{model}: {v}");
    }
    assert_eq!(api.post("/prices", price(Value::Null)).await.0, 200);
    let (_, costs) = api.get("/costs").await;
    assert_eq!(costs["prices"], json!([]), "{costs}");

    let (code, v) = api
        .post("/cloud/catalog/https%3A%2F%2Fexample.com/open", json!({}))
        .await;
    assert_eq!(code, 404, "only catalogue pages open: {v}");

    let body = |max: Value| {
        json!({"name": "box", "provider": "hetzner", "size": "cx23", "region": "fsn1",
            "accept_monthly": max})
    };
    for (max, want) in [(json!(null), 422), (json!(0), 400), (json!(5.59), 422)] {
        let (code, v) = api.post("/machines", body(max)).await;
        assert_eq!(code, want, "{v}");
    }
    assert_eq!(created.load(std::sync::atomic::Ordering::SeqCst), 0);

    let (code, v) = api
        .post("/machines/box/delete", json!({"confirm": "bxo"}))
        .await;
    assert_eq!(code, 400, "{v}");

    // Hosts: what the user typed never becomes an option.
    let (code, _) = api
        .post(
            "/hosts",
            json!({"kind": "ssh", "name": "--json", "target": "a@b"}),
        )
        .await;
    assert_eq!(code, 400);
    let (code, v) = api
        .post(
            "/hosts",
            json!({"kind": "ssh", "name": "box", "target": "-oProxyCommand=calc"}),
        )
        .await;
    assert_eq!(code, 422, "{v}");
    api.ok(
        "/hosts",
        json!({"kind": "ssh", "name": "box", "target": "me@192.0.2.9", "port": 2222}),
    )
    .await;
    let (_, v) = api.get("/hosts").await;
    assert_eq!(v["hosts"][0]["name"], "box", "{v}");

    // The Orchestrator's workers may run there, once the user says so.
    let id = api.project(&tmp.path().join("app")).await;
    let at = format!("/projects/{id}/orchestrator");
    let set = format!("{at}/machines");
    let v = api
        .ok(&set, json!({"machines": ["box"], "work_here": false}))
        .await;
    assert_eq!(v["settings"]["machines"], json!(["box"]), "{v}");
    for wrong in [
        json!({"machines": ["nowhere"], "work_here": true}),
        json!({"machines": ["--only-here"], "work_here": true}),
        json!({"machines": [], "work_here": false}),
    ] {
        let (code, v) = api.post(&set, wrong).await;
        assert!(code >= 400, "{v}");
    }
    let (_, v) = api.get(&at).await;
    assert_eq!(v["settings"]["machines"], json!(["box"]), "{v}");
    assert_eq!(v["settings"]["work_here"], false, "{v}");
    let v = api
        .ok(&set, json!({"machines": [], "work_here": true}))
        .await;
    assert_eq!(v["settings"]["machines"], json!([]), "{v}");
    api.ok("/hosts/box/remove", json!({})).await;
    let (_, v) = api.get("/hosts").await;
    assert_eq!(v["hosts"], json!([]), "{v}");
}
