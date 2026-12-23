//! `director update` against a local stand-in for the releases API: a newer
//! release is installed only when its checksum matches, a tampered one is
//! refused with nothing written, and the same version is left alone.

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::routing::get;
use serde_json::json;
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
    let mut c = std::process::Command::new(director_bin());
    c.args(["update", "--source", source, "--install-to"])
        .arg(to);
    if check {
        c.arg("--check");
    }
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
