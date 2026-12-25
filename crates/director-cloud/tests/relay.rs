//! The relay over real HTTP on this machine (spec §155 self-hosted, §154).

use std::sync::Arc;

use director_cloud::{
    Cloud, FolderStore, ObjectStore, Pairing, Put, Relay, RelayStore, StoreError, seal::Sealer,
};
use director_vcs::{Strategy, Vcs};

async fn serve(dir: &std::path::Path) -> (String, Arc<Relay>, String) {
    let (relay, admin) = Relay::open(dir).expect("relay");
    let admin = admin.expect("first start makes an admin token");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let app = director_cloud::relay::router(Arc::clone(&relay));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), relay, admin)
}

#[tokio::test]
async fn devices_share_a_project_through_the_relay() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (base, relay, admin) = serve(&tmp.path().join("relay")).await;
    // Restarting does not make a new admin token.
    assert!(
        Relay::open(&tmp.path().join("relay"))
            .expect("reopen")
            .1
            .is_none()
    );

    let repo = tmp.path().join("laptop/repo");
    let state = tmp.path().join("laptop/state");
    std::fs::create_dir_all(&repo).expect("repo");
    std::fs::write(repo.join("a.txt"), "hello\n").expect("write");
    let vcs = Vcs::init(&state.join("vcs")).expect("vcs");
    let (project, key) = vcs.identity().expect("identity");

    // The admin adds the laptop and a phone over HTTP.
    let http = reqwest::Client::new();
    let mint = |name: &str, project: &str| {
        http.post(format!("{base}/v1/devices"))
            .bearer_auth(&admin)
            .json(&serde_json::json!({ "name": name, "project": project }))
            .send()
    };
    let resp = mint("laptop", &project).await.expect("mint");
    assert!(resp.status().is_success());
    let laptop_token = resp.json::<serde_json::Value>().await.expect("json")["token"]
        .as_str()
        .expect("token")
        .to_owned();
    let phone_token = relay.add_device("phone", &project).await.expect("phone");
    // A device token cannot mint tokens.
    let refused = http
        .post(format!("{base}/v1/devices"))
        .bearer_auth(&laptop_token)
        .json(&serde_json::json!({ "name": "x", "project": project }))
        .send()
        .await
        .expect("send");
    assert_eq!(refused.status(), 403);

    let store: Arc<dyn ObjectStore> =
        Arc::new(RelayStore::new(&base, &laptop_token).expect("relay store"));
    let cloud = Cloud::new(Arc::clone(&store), &vcs, "laptop").expect("cloud");
    let v = director_core::versions::checkpoint(
        &vcs,
        &repo,
        &state,
        director_core::versions::Options::new(director_vcs::CheckpointKind::User, "one"),
    )
    .await
    .expect("checkpoint")
    .id;
    let pushed = cloud.push(&vcs, &v, &[], None).await.expect("push");
    assert!(pushed.browsable, "a phone can look at the files");

    // The relay's disk holds no plaintext.
    let disk = FolderStore::new(tmp.path().join("relay/store")).expect("disk");
    for k in disk.list("").await.expect("list") {
        let (b, _) = disk.get(&k).await.expect("get").expect("value");
        assert!(!b.windows(5).any(|w| w == b"hello"), "{k}");
    }

    // A second device pairs from a link and catches up.
    let link = Pairing {
        relay: base.clone(),
        token: phone_token.clone(),
        project: project.clone(),
        key: key.clone(),
        device: "phone".into(),
        live: None,
    }
    .link()
    .expect("link");
    let p = Pairing::from_link(&link).expect("parse");
    let repo2 = tmp.path().join("phone/repo");
    let state2 = tmp.path().join("phone/state");
    std::fs::create_dir_all(&repo2).expect("repo2");
    let vcs2 = Vcs::join(&state2.join("vcs"), &p.project, &p.key).expect("join");
    let store2: Arc<dyn ObjectStore> =
        Arc::new(RelayStore::new(&p.relay, &p.token).expect("store2"));
    let cloud2 = Cloud::new(store2, &vcs2, "phone").expect("cloud2");
    let out = cloud2
        .catch_up(&vcs2, &repo2, &state2, Strategy::Manual)
        .await
        .expect("catch up");
    assert!(out.started);
    assert_eq!(
        std::fs::read_to_string(repo2.join("a.txt")).expect("read"),
        "hello\n"
    );

    // The phone lists the version's files and reads a copy, which matches
    // the SHA-256 in the index (ADR-042).
    let sealer = director_cloud::seal::Sealer::new(&p.key).expect("sealer");
    let phone = RelayStore::new(&p.relay, &p.token).expect("phone");
    let open = |k: String, b: Vec<u8>| sealer.open(&k, &b).expect("open");
    let ik = format!("p/{project}/b/{}", v.to_hex());
    let (b, _) = phone.get(&ik).await.expect("get").expect("index");
    let index: director_cloud::browse::Index =
        serde_json::from_slice(&open(ik, b)).expect("index json");
    let a = index
        .files
        .iter()
        .find(|f| f.path == "a.txt")
        .expect("a.txt listed");
    assert!(a.text);
    let tk = format!("p/{project}/t/{}", a.blob);
    let (b, _) = phone.get(&tk).await.expect("get").expect("copy");
    let text = open(tk, b);
    assert_eq!(text, b"hello\n");
    assert_eq!(
        director_tools::sha256_hex(std::str::from_utf8(&text).expect("utf8")),
        a.sha256
    );

    // Tokens are confined to their project and stop working when revoked.
    let other = RelayStore::new(&base, &phone_token).expect("other");
    assert!(matches!(
        other.get("p/someone-else/head").await,
        Err(StoreError::Unauthorized(_))
    ));
    assert!(matches!(
        other.list("").await,
        Err(StoreError::Unauthorized(_))
    ));
    let head = format!("p/{project}/head");
    assert!(matches!(
        other.put(&head, b"x".to_vec(), Put::IfAbsent).await,
        Err(StoreError::Conflict)
    ));
    // Devices cannot overwrite or delete what others rely on.
    assert!(matches!(
        other.put(&head, b"x".to_vec(), Put::Any).await,
        Err(StoreError::Unauthorized(_))
    ));
    assert!(matches!(
        other.delete(&head).await,
        Err(StoreError::Unauthorized(_))
    ));
    assert!(relay.revoke("phone").await.expect("revoke"));
    assert!(matches!(
        other.get(&head).await,
        Err(StoreError::Unauthorized(_))
    ));
    assert!(!relay.revoke("admin").await.expect("admin stays"));
    assert!(matches!(
        RelayStore::new(&base, "drt_wrong")
            .expect("bad")
            .get(&head)
            .await,
        Err(StoreError::Unauthorized(_))
    ));
    // Plain http is refused anywhere but this machine.
    assert!(RelayStore::new("http://relay.example", "t").is_err());

    // The web client is served with a strict content policy.
    let page = http.get(format!("{base}/")).send().await.expect("page");
    let csp = page
        .headers()
        .get("content-security-policy")
        .expect("csp")
        .to_str()
        .expect("str")
        .to_owned();
    assert!(csp.contains("script-src 'self'") && csp.contains("connect-src 'self'"));
    assert!(page.text().await.expect("text").contains("/app.js"));
    for asset in [
        "/app.js",
        "/seal.js",
        "/push.js",
        "/live.js",
        "/work.js",
        "/web.js",
        "/say.js",
        "/sw.js",
        "/icon.svg",
        "/manifest.webmanifest",
        "/app.css",
    ] {
        assert!(
            http.get(format!("{base}{asset}"))
                .send()
                .await
                .expect("asset")
                .status()
                .is_success()
        );
    }
    // Its words in the language of the phone, and nothing that is no language.
    let say = |l: &str| http.get(format!("{base}/say/{l}.json")).send();
    let words: std::collections::BTreeMap<String, String> = say("pt-BR")
        .await
        .expect("words")
        .json()
        .await
        .expect("json");
    assert_eq!(words["Terminals"], "Terminais");
    assert_eq!(say("xx").await.expect("none").status(), 404);
}

/// The phone's sealer (WebCrypto, in seal.js) and the Rust one agree.
/// Runs where Node is installed; CI's runners have it.
#[tokio::test]
async fn browser_and_rust_seal_the_same_way() {
    let Ok(out) = std::process::Command::new("node").arg("--version").output() else {
        eprintln!("node not found; skipped");
        return;
    };
    if !out.status.success() {
        return;
    }
    let key = "8f".repeat(32);
    let sealer = Sealer::new(&key).expect("sealer");
    let from_rust = sealer
        .seal("p/x/j/1/job", b"{\"from\":\"rust\"}")
        .expect("seal");
    let tmp = tempfile::tempdir().expect("tmp");
    let seal_js = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app/seal.js");
    std::fs::copy(&seal_js, tmp.path().join("seal.mjs")).expect("copy");
    let script = tmp.path().join("check.mjs");
    std::fs::write(
        &script,
        r#"
import { sealer, fromHex } from "./seal.mjs";
const [key, sealedHex] = process.argv.slice(2);
const s = await sealer(key);
const plain = new TextDecoder().decode(await s.open("p/x/j/1/job", fromHex(sealedHex)));
if (plain !== '{"from":"rust"}') throw new Error("open: " + plain);
let wrongKey = false;
try { await s.open("p/x/j/2/job", fromHex(sealedHex)); } catch { wrongKey = true; }
if (!wrongKey) throw new Error("opened under another storage key");
const mine = await s.seal("p/x/head", new TextEncoder().encode("from js"));
console.log(Array.from(mine, (b) => b.toString(16).padStart(2, "0")).join(""));
"#,
    )
    .expect("script");
    let hex: String = from_rust.iter().map(|b| format!("{b:02x}")).collect();
    let out = std::process::Command::new("node")
        .arg(&script)
        .arg(&key)
        .arg(&hex)
        .output()
        .expect("node");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let js_hex = String::from_utf8(out.stdout).expect("utf8");
    let js = director_cloud_hex(js_hex.trim());
    assert_eq!(sealer.open("p/x/head", &js).expect("open js"), b"from js");
}

fn director_cloud_hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}
