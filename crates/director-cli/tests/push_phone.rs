//! A finished agent pings the paired phone (ADR-053, O-I11), from the
//! computer's journal through the real program to a stand-in push service,
//! with the phone's side in the page's own JavaScript. Needs Node, like the
//! sealing test; CI's runners have it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use director_cloud::{ObjectStore, Put, RelayStore, seal::Sealer};
use director_contracts::{BudgetLimits, GoalContract, TaskState};
use director_core::{Journal, Kernel, home};
use serde_json::{Value, json};

/// Makes what a phone's browser makes: its keys, and the project's pair.
const PHONE: &str = r#"
import { newPair, b64url } from "./push.mjs";
const k = await crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-256" }, true, ["deriveBits"]);
console.log(JSON.stringify({
  pair: await newPair(),
  p256dh: b64url(await crypto.subtle.exportKey("raw", k.publicKey)),
  auth: b64url(crypto.getRandomValues(new Uint8Array(16))),
  jwk: await crypto.subtle.exportKey("jwk", k.privateKey),
}));
"#;

/// Checks who sent it and decrypts it, as a push service and a browser do.
const READ: &str = r#"
import { readFileSync } from "node:fs";
import { fromB64url } from "./push.mjs";
const { phone, authorization, body, audience } = JSON.parse(readFileSync(process.argv[2], "utf8"));
const enc = new TextEncoder();
const cat = (...a) => Uint8Array.from(a.flatMap((x) => [...x]));
const [, head, claims, sig, k] = authorization.match(/^vapid t=([\w-]+)\.([\w-]+)\.([\w-]+), k=([\w-]+)$/);
if (k !== phone.pair.p) throw new Error("another key");
const vk = await crypto.subtle.importKey("raw", fromB64url(k), { name: "ECDSA", namedCurve: "P-256" }, false, ["verify"]);
if (!(await crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, vk, fromB64url(sig), enc.encode(`${head}.${claims}`))))
  throw new Error("the signature is not right");
const c = JSON.parse(new TextDecoder().decode(fromB64url(claims)));
const left = c.exp - Date.now() / 1000;
if (c.aud !== audience || left < 60 || left > 86400) throw new Error("claims: " + JSON.stringify(c));

const b = fromB64url(body);
const salt = b.slice(0, 16), n = b[20], theirs = b.slice(21, 21 + n), sealed = b.slice(21 + n);
const mine = await crypto.subtle.importKey("jwk", phone.jwk, { name: "ECDH", namedCurve: "P-256" }, false, ["deriveBits"]);
const pub = await crypto.subtle.importKey("raw", theirs, { name: "ECDH", namedCurve: "P-256" }, false, []);
const shared = await crypto.subtle.deriveBits({ name: "ECDH", public: pub }, mine, 256);
const hkdf = async (ikm, salt, info, len) =>
  new Uint8Array(await crypto.subtle.deriveBits({ name: "HKDF", hash: "SHA-256", salt, info },
    await crypto.subtle.importKey("raw", ikm, "HKDF", false, ["deriveBits"]), len * 8));
const ikm = await hkdf(shared, fromB64url(phone.auth), cat(enc.encode("WebPush: info\0"), fromB64url(phone.p256dh), theirs), 32);
const key = await crypto.subtle.importKey("raw", await hkdf(ikm, salt, enc.encode("Content-Encoding: aes128gcm\0"), 16), "AES-GCM", false, ["decrypt"]);
const iv = await hkdf(ikm, salt, enc.encode("Content-Encoding: nonce\0"), 12);
const plain = new Uint8Array(await crypto.subtle.decrypt({ name: "AES-GCM", iv }, key, sealed));
if (plain.at(-1) !== 2) throw new Error("the padding is not right");
console.log(new TextDecoder().decode(plain.slice(0, -1)));
"#;

fn node(dir: &Path, script: &str, arg: Option<&Path>) -> Value {
    std::fs::write(dir.join("step.mjs"), script).expect("script");
    let o = Command::new("node")
        .arg(dir.join("step.mjs"))
        .args(arg)
        .output()
        .expect("node");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    serde_json::from_slice(&o.stdout).expect("json")
}

#[derive(Default)]
struct Service {
    got: Mutex<Vec<(HeaderMap, Vec<u8>)>>,
    gone: std::sync::atomic::AtomicBool,
}

async fn push(State(s): State<Arc<Service>>, h: HeaderMap, b: axum::body::Bytes) -> StatusCode {
    if s.gone.load(std::sync::atomic::Ordering::SeqCst) {
        return StatusCode::GONE;
    }
    s.got.lock().expect("lock").push((h, b.to_vec()));
    StatusCode::CREATED
}

async fn listen() -> (tokio::net::TcpListener, String) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}", l.local_addr().expect("addr"));
    (l, url)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_agent_pings_the_phone_and_a_muted_project_does_not() {
    if !Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        eprintln!("node not found; skipped");
        return;
    }
    let t = tempfile::tempdir().expect("tmp");
    let (home, repo) = (t.path().join("home"), t.path().join("app"));
    std::fs::create_dir_all(&repo).expect("repo");
    std::fs::write(repo.join("a.txt"), "a").expect("file");
    let repo = repo.canonicalize().expect("repo");
    let js = t.path().join("js");
    std::fs::create_dir_all(&js).expect("js");
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("../director-cloud/src/app");
    let script = std::fs::read_to_string(page.join("push.js")).expect("push.js");
    std::fs::write(js.join("push.mjs"), script.replace("./say.js", "./say.mjs")).expect("copy");
    std::fs::copy(page.join("say.js"), js.join("say.mjs")).expect("copy");

    let service = Arc::new(Service::default());
    let (l, origin) = listen().await;
    let app = axum::Router::new()
        .route("/send/{phone}", axum::routing::post(push))
        .with_state(service.clone());
    tokio::spawn(async move { axum::serve(l, app).await.expect("service") });

    let (relay, admin) = director_cloud::Relay::open(&t.path().join("relay")).expect("relay");
    let admin = admin.expect("admin");
    let (l, base) = listen().await;
    tokio::spawn(director_cloud::relay::serve(relay.clone(), l));

    let director = |token: &str, args: &[&str]| {
        let bin = std::env::var_os("DIRECTOR_TEST_BIN")
            .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from);
        let mut c = tokio::process::Command::new(bin);
        c.args(args)
            .current_dir(&repo)
            .env("DIRECTOR_HOME", &home)
            .env("DIRECTOR_RELAY_TOKEN", token)
            .env("DIRECTOR_PUSH_SERVICE", &origin)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        c
    };
    let ok = |mut c: tokio::process::Command| async move {
        let o = c.output().await.expect("director");
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "{err}");
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    ok(director("", &["versions", "init"])).await;
    let state = home::project_state_dir(&home, &repo);
    let vcs = director_vcs::Vcs::open(&state.join("vcs")).expect("vcs");
    let (project, key) = vcs.identity().expect("identity");
    let token = director_cloud::relay::add_device_remote(&base, &admin, "laptop", &project)
        .await
        .expect("token");
    ok(director(&token, &["cloud", "connect", "relay", &base])).await;

    // The phone turns notifications on, with its own token.
    let phone = node(&js, PHONE, None);
    let its = relay.add_device("phone", &project).await.expect("phone");
    let store = RelayStore::new(&base, &its).expect("store");
    let sealer = Sealer::new(&key).expect("sealer");
    let put = |rest: &str, v: Value, cond: Put| {
        let key = format!("p/{project}/{rest}");
        let sealed = sealer.seal(&key, v.to_string().as_bytes()).expect("seal");
        let store = &store;
        async move { store.put(&key, sealed, cond).await }
    };
    put("vapid", phone["pair"].clone(), Put::IfAbsent)
        .await
        .expect("pair");
    let at = json!({ "endpoint": format!("{origin}/send/1"), "p256dh": phone["p256dh"],
        "auth": phone["auth"], "origin": "https://relay.example" });
    put("push/laptop", at.clone(), Put::Any)
        .await
        .expect_err("a phone speaks for itself alone");
    put("push/phone", at.clone(), Put::Any).await.expect("on");
    // One that points into this computer's network is never called.
    let evil = relay.add_device("evil", &project).await.expect("evil");
    let store2 = RelayStore::new(&base, &evil).expect("store");
    let k = format!("p/{project}/push/evil");
    let mut inside = at.clone();
    inside["endpoint"] = json!(format!("{base}/v1/devices"));
    let sealed = sealer
        .seal(&k, inside.to_string().as_bytes())
        .expect("seal");
    store2.put(&k, sealed, Put::Any).await.expect("put");
    let v = ok(director(&token, &["cloud", "notify", "--json", "hello"])).await;
    let v: Value = serde_json::from_str(&v).expect("json");
    assert_eq!(v["sent"], 1, "{v}");
    assert!(
        v["failed"][0].as_str().is_some_and(|f| f.contains("evil")),
        "{v}"
    );
    relay.revoke("evil").await.expect("revoke");

    // The computer works, and an agent ends.
    let _serve = director(&token, &["serve", "--port", "0"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("serve");
    let file = home.join("server").join("server.json");
    for _ in 0..240 {
        if file.is_file() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    // Its first look at what is there already.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let journal = state.join("director.db");
    let end = |what: &'static str| {
        let journal = &journal;
        async move {
            let j = Journal::open(journal).await.expect("journal");
            let goal = GoalContract::from_objective(what, Vec::new());
            let mut k = Kernel::start(j, goal, "mock/scripted", BudgetLimits::default(), None)
                .await
                .expect("kernel");
            for s in [TaskState::Understanding, TaskState::Failed] {
                k.transition(s, "test").await.expect("transition");
            }
        }
    };
    let sent = || service.got.lock().expect("lock").len();
    let until = |n: usize| async move {
        for _ in 0..240 {
            if sent() >= n {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        false
    };
    end("fix the login page").await;
    assert!(until(2).await, "the phone never heard of it");
    let (h, body) = service.got.lock().expect("lock")[1].clone();
    assert_eq!(h["content-encoding"], "aes128gcm");
    assert!(h.contains_key("ttl"));
    let given = t.path().join("given.json");
    let hex: String = body.iter().map(|b| format!("{b:02x}")).collect();
    assert!(!String::from_utf8_lossy(&body).contains("login"));
    let msg = json!({ "phone": phone, "authorization": h["authorization"].to_str().expect("text"),
        "body": b64url(&hex), "audience": origin });
    std::fs::write(&given, msg.to_string()).expect("given");
    let shown = node(&js, READ, Some(&given));
    assert_eq!(shown["title"], "app: fix the login page", "{shown}");
    assert_eq!(shown["body"], "Failed", "{shown}");

    // It is in the inbox, where the command line reads it.
    let list = ok(director(&token, &["inbox"])).await;
    assert!(list.contains("fix the login page"), "{list}");
    ok(director(&token, &["inbox", "read", "1"])).await;
    let list = ok(director(&token, &["inbox"])).await;
    assert!(list.contains("Nothing new"), "{list}");

    // A muted project is listed and stays silent.
    ok(director(&token, &["inbox", "mute"])).await;
    end("a quiet one").await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(sent(), 2, "a muted project made a sound");
    let list = ok(director(&token, &["inbox"])).await;
    assert!(list.contains("a quiet one"), "{list}");

    // A phone that is gone is forgotten, and a revoked one as well.
    let there = || async {
        let key = format!("p/{project}/push/phone");
        store.get(&key).await.expect("get").is_some()
    };
    assert!(there().await);
    service
        .gone
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let v = ok(director(&token, &["cloud", "notify", "--json", "x"])).await;
    assert!(v.contains("\"gone\": 1"), "{v}");
    assert!(!there().await);
    put("push/phone", at, Put::Any).await.expect("again");
    relay.revoke("phone").await.expect("revoke");
    let store = RelayStore::new(&base, &token).expect("store");
    let left = store
        .get(&format!("p/{project}/push/phone"))
        .await
        .expect("get");
    assert!(left.is_none());
}

/// base64url of hex, for the script.
fn b64url(hex: &str) -> String {
    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let bits: Vec<u8> = hex
        .chars()
        .filter_map(|c| c.to_digit(16))
        .flat_map(|d| (0..4).rev().map(move |i| u8::from(d >> i & 1 == 1)))
        .collect();
    bits.chunks(6)
        .map(|c| {
            let v = (0..6).fold(0, |a, i| {
                a << 1 | usize::from(c.get(i).copied().unwrap_or(0))
            });
            char::from(B64[v])
        })
        .collect()
}
