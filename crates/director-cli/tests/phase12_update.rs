//! `director update` against a local stand-in for the releases API: a newer
//! release is installed only when its checksum matches, a tampered one is
//! refused with nothing written, and the same version is left alone. With a
//! key, the checksums must be signed by it (parity row O-J07).

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::routing::get;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn director_bin() -> PathBuf {
    std::env::var_os("DIRECTOR_TEST_BIN")
        .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from)
}

fn asset_name() -> String {
    format!(
        "director-{}-{}{}",
        std::env::consts::ARCH,
        std::env::consts::OS,
        std::env::consts::EXE_SUFFIX
    )
}

struct Release {
    tag: String,
    binary: Vec<u8>,
    sums: String,
    base: String,
}

async fn serve(tag: &str, binary: &[u8], tamper: bool) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let hash: String = Sha256::digest(if tamper { b"other".as_slice() } else { binary })
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let r = Arc::new(Release {
        tag: tag.into(),
        binary: binary.to_vec(),
        sums: format!("{hash}  {}\n", asset_name()),
        base: base.clone(),
    });
    let app = Router::new()
        .route(
            "/latest",
            get(|State(r): State<Arc<Release>>| async move {
                axum::Json(json!({"tag_name": r.tag, "assets": [
                    {"name": asset_name(), "browser_download_url": format!("{}/bin", r.base)},
                    {"name": "SHA256SUMS", "browser_download_url": format!("{}/sums", r.base)},
                ]}))
            }),
        )
        .route(
            "/bin",
            get(|State(r): State<Arc<Release>>| async move { r.binary.clone() }),
        )
        .route(
            "/sums",
            get(|State(r): State<Arc<Release>>| async move { r.sums.clone() }),
        )
        .with_state(r);
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("{base}/latest")
}

fn update(source: &str, to: &std::path::Path, check: bool) -> (bool, String) {
    update_with(source, to, if check { &["--check"] } else { &[] })
}

fn update_with(source: &str, to: &std::path::Path, more: &[&str]) -> (bool, String) {
    let mut c = std::process::Command::new(director_bin());
    c.args(["update", "--source", source, "--install-to"])
        .arg(to)
        .args(more)
        .env_remove("DIRECTOR_UPDATE_KEY");
    let out = c.output().expect("director");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

#[tokio::test(flavor = "multi_thread")]
async fn updates_install_only_with_a_matching_checksum() {
    let tmp = tempfile::tempdir().expect("tmp");
    let to = tmp.path().join("director-new");
    let binary = b"pretend this is director 99".to_vec();

    let src = serve("v99.0.0", &binary, false).await;
    let (ok, text) = update(&src, &to, true);
    assert!(ok && text.contains("v99.0.0 is available"), "{text}");
    assert!(!to.exists(), "--check installs nothing");
    let (ok, text) = update(&src, &to, false);
    assert!(ok, "{text}");
    assert_eq!(std::fs::read(&to).expect("installed"), binary);

    std::fs::remove_file(&to).expect("rm");
    let src = serve("v99.0.0", &binary, true).await;
    let (ok, text) = update(&src, &to, false);
    assert!(
        !ok && text.contains("does not match its checksum"),
        "{text}"
    );
    assert!(!to.exists(), "nothing written");

    let src = serve(&format!("v{}", env!("CARGO_PKG_VERSION")), &binary, false).await;
    let (ok, text) = update(&src, &to, false);
    assert!(ok && text.contains("up to date"), "{text}");
    assert!(!to.exists());

    let (ok, text) = update("http://example.com/latest", &to, false);
    assert!(!ok && text.contains("https"), "{text}");
}

/// What `PRETEND` signs was made with a key of which only the public half
/// was kept.
const PRETEND: &[u8] = b"pretend this is director 99";
const SUMS: &str = include_str!("fixtures/update/SHA256SUMS");
const SIGNATURE: &str = include_str!("fixtures/update/SHA256SUMS.sig");
const KEY: &str = include_str!("fixtures/update/key.pub");
const OTHER: &str = include_str!("fixtures/update/other.pub");

/// A releases API as GitHub has it: `/latest` is the newest release, and the
/// list has a candidate before it.
async fn serve_signed(tag: &str, sums: &'static str, signature: Option<&'static str>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let release = |tag: &str, candidate: bool| {
        let file = |name: &str, at: &str| json!({"name": name, "browser_download_url": format!("{base}/{at}")});
        let mut assets = vec![
            file(&asset_name(), "bin"),
            file("SHA256SUMS", "sums"),
            file("latest.json", &format!("{tag}/latest.json")),
        ];
        if signature.is_some() {
            assets.push(file("SHA256SUMS.sig", "sig"));
        }
        json!({"tag_name": tag, "prerelease": candidate, "html_url": format!("{base}/{tag}"),
            "body": "What is new", "assets": assets})
    };
    let stable = release(tag, false);
    let all = json!([release("v99.1.0-rc.1", true), stable]);
    let app = Router::new()
        .route(
            "/releases/latest",
            get(move || async { axum::Json(stable) }),
        )
        .route("/releases", get(move || async { axum::Json(all) }))
        .route("/bin", get(|| async { PRETEND }))
        .route("/sums", get(move || async move { sums }))
        .route("/sig", get(move || async move { signature.unwrap_or("") }));
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("{base}/releases/latest")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_release_must_be_signed_by_the_key_a_build_knows() {
    let tmp = tempfile::tempdir().expect("tmp");
    let to = tmp.path().join("director-new");
    let src = serve_signed("v99.0.0", SUMS, Some(SIGNATURE)).await;

    let (ok, text) = update_with(&src, &to, &["--key", KEY]);
    assert!(ok && text.contains("Installed Director v99.0.0"), "{text}");
    assert_eq!(std::fs::read(&to).expect("installed"), PRETEND);
    std::fs::remove_file(&to).expect("rm");

    let refused = |(ok, text): (bool, String), why: &str| {
        assert!(!ok && text.contains(why), "{text}");
        assert!(text.contains("nothing was installed"), "{text}");
        assert!(!to.exists(), "nothing written");
    };
    refused(
        update_with(&src, &to, &["--key", OTHER]),
        "not signed by who makes Director",
    );
    // The checksums fit the binary, but they are not what was signed.
    let changed: &'static str = Box::leak(format!("{SUMS}\n").into_boxed_str());
    let src2 = serve_signed("v99.0.0", changed, Some(SIGNATURE)).await;
    refused(
        update_with(&src2, &to, &["--key", KEY]),
        "not signed by who makes Director",
    );
    let src3 = serve_signed("v99.0.0", SUMS, None).await;
    refused(update_with(&src3, &to, &["--key", KEY]), "is not signed");
    // An older release, signed as it should be, under a newer name.
    let src4 = serve_signed("v99.0.1", SUMS, Some(SIGNATURE)).await;
    refused(
        update_with(&src4, &to, &["--key", KEY]),
        "signed as another version",
    );

    let look = |more: &[&str]| -> Value {
        let (ok, text) = update_with(&src, &to, &[&["--check", "--json"], more].concat());
        assert!(ok, "{text}");
        serde_json::from_str(&text).expect("json")
    };
    let v = look(&[]);
    assert_eq!(
        (&v["latest"], &v["newer"]),
        (&json!("99.0.0"), &json!(true))
    );
    assert_eq!(v["notes"], "What is new");
    let v = look(&["--rc"]);
    assert_eq!(v["latest"], "99.1.0-rc.1");
    assert!(
        v["manifest"]
            .as_str()
            .is_some_and(|m| m.ends_with("/v99.1.0-rc.1/latest.json")),
        "{v}"
    );
}
